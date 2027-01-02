// SPDX-License-Identifier: GPL-3.0-or-later
// Capture data and test cases from liquidctl tests/test_hydro_platinum.py,
// Jonas Malaco and contributors, GPL-3.0-or-later.
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use super::fake::*;
use crate::{cooling, protocol, with_mutex};
use nocue_core::{
    color::Rgb,
    cooling::OwnRule,
    device::{ChannelKind, CoolerRescue, DeviceMode, Duties, Family, Fault, Handback, Which},
    option::Options,
};

#[test]
fn find_never_touches_a_cooler_and_custody_never_opens_one() {
    let rig = Rig::new(0x0c18);
    let found = rig.family.find().unwrap();
    assert_eq!(found.len(), 1);
    assert!(!found[0].is_tested);
    assert_eq!(rig.family.open(&rig.id, &Options::new(), &limit()).err().unwrap().fault, Fault::NotAllowed);
    let since = Instant::now();
    for stage in 0..=2 {
        if stage == 1 {
            rig.permit();
        }
        let _dev = if stage == 2 { Some(rig.open().unwrap()) } else { None };
        rig.family.distrust();
        for which in [Which::All, Which::Others, Which::Silent { since, patience: Duration::ZERO }, Which::Unheard { since }] {
            assert_eq!(rig.family.hand_back(which, &limit()), Handback::Done { rescued: false });
        }
        assert_eq!(rig.family.hand_back_one(&rig.id, &limit()), Handback::Done { rescued: false });
        assert!(!rig.family.is_concerned());
        assert_eq!(rig.opens(), usize::from(stage == 2));
    }
    assert_eq!(rig.commands(), [(0, 255), (0, 20), (0, 255)]);
    assert!(!rig.device.open.load(Ordering::Acquire));
}

#[test]
fn all_supported_products_have_their_documented_channels_zones_and_full_speed_start() {
    for (pid, fans, fan_leds) in [
        (0x0c17, 2u8, 4),
        (0x0c18, 2, 4),
        (0x0c19, 2, 16),
        (0x0c20, 2, 0),
        (0x0c21, 2, 0),
        (0x0c22, 3, 0),
        (0x0c29, 2, 0),
        (0x0c30, 1, 0),
        (0x0c35, 2, 0),
        (0x0c36, 2, 0),
        (0x0c37, 3, 0),
        (0x0c40, 2, 0),
        (0x0c41, 3, 0),
    ] {
        let rig = Rig::new(pid);
        let dev = rig.open().unwrap();
        let found = rig.family.find().unwrap();
        assert_eq!(dev.identity().id, rig.id);
        assert_eq!(dev.identity().name, found[0].name);
        assert_eq!(dev.identity().firmware.as_deref(), Some("1.1.15"));
        assert!(!dev.identity().is_tested);
        assert!(dev.options().is_empty());
        assert!(dev.has_coolant());
        assert_eq!(dev.channels()[0].kind, ChannelKind::Pump);
        assert_eq!(dev.channels().len(), usize::from(fans) + 1);
        for (i, ch) in dev.channels().iter().enumerate() {
            assert_eq!(usize::from(ch.index), i);
            assert_eq!(ch.key, i.to_string());
            assert!(ch.tells_duty);
            if i > 0 {
                assert_eq!(ch.kind, ChannelKind::Fan);
            }
        }
        let abilities = dev.self_driving().unwrap().abilities();
        assert_eq!((abilities.most_points, &abilities.steps[&0][..], abilities.steps.len()), (7, &[50, 67, 100][..], 1));
        let expected = if fans == 3 { vec![(0, 255), (3, 20), (0, 20), (0, 255)] } else { vec![(0, 255), (0, 20), (0, 255)] };
        assert_eq!(rig.commands(), expected);
        assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
        assert!(dev.read(&limit()).unwrap().channels.iter().all(|c| c.duty == Some(100)));
        let lights = dev.clone().lights().unwrap();
        assert_eq!(lights.identity(), dev.identity());
        let n = 16 + fan_leds * usize::from(fans);
        assert_eq!(lights.led_count(), n);
        assert_eq!(lights.zones().len(), if fan_leds == 0 { 1 } else { 3 });
        assert_eq!(lights.zones()[0].id, "pump");
        assert_eq!(lights.zones()[0].count, 16);
        for (i, zone) in lights.zones().iter().skip(1).enumerate() {
            assert_eq!(zone.id, format!("fan{}", i + 1));
            assert_eq!(zone.count, fan_leds);
            assert_eq!(zone.offset, 16 + i * fan_leds);
        }
        lights.show(&vec![Rgb::WHITE; n], &limit()).unwrap();
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        assert_eq!(rig.opens(), 1);
        assert!(!rig.device.state.lock().unwrap().lights);
        dev.close();
        assert!(!rig.device.open.load(Ordering::Acquire));
    }
}

#[test]
fn known_unsafe_variants_have_an_explanation_and_no_traffic() {
    for (pid, word) in [(0x0c2d, "stop"), (0x0c14, "graphics card")] {
        let rig = Rig::new(pid);
        assert_eq!(rig.family.find().unwrap().len(), 1);
        let err = rig.open().err().unwrap();
        assert_eq!(err.fault, Fault::NotAllowed);
        assert!(err.message.contains(word));
        assert_eq!(rig.opens(), 0);
        assert!(rig.sends().is_empty());
    }
}

#[test]
fn unsafe_or_nonsensical_firmware_never_gets_a_cooling_or_lighting_packet() {
    for version in [[0x10, 32], [0x0f, 255], [0, 0], [255, 255]] {
        let rig = Rig::new(0x0c17);
        rig.device.state.lock().unwrap().firmware = version;
        let error = rig.open().err().unwrap();
        if version[0] == 0x10 {
            assert_eq!(error.fault, Fault::NotAllowed);
        }
        assert_eq!(rig.commands(), [(0, 0xff)]);
        assert!(!rig.device.open.load(Ordering::Acquire));
    }
}

#[test]
fn rejects_unrelated_collections_and_bad_lengths_before_open() {
    for change in 0..6 {
        let rig = Rig::new(0x0c20);
        let mut infos = rig.hid.infos.lock().unwrap();
        match change {
            0 => infos[0].vendor_id = 1,
            1 => infos[0].interface = Some(1),
            2 => infos[0].product_id = 0x0c10,
            3 => infos[0].input_len = 64,
            4 => infos[0].output_len = usize::MAX,
            _ => infos.clear(),
        }
        drop(infos);
        rig.permit();
        let result = rig.family.open(&rig.id, &Options::new(), &limit());
        if matches!(change, 3 | 4) {
            assert_eq!(result.err().unwrap().fault, Fault::BadReply);
        } else {
            assert!(result.unwrap().is_none())
        }
        assert_eq!(rig.opens(), 0);
    }
}

#[test]
fn a_failed_serial_read_keeps_the_controlled_identity_and_the_original_permission() {
    let rig = Rig::new(0x0c18);
    rig.hid.infos.lock().unwrap()[0].serial = Some("SER123".into());
    let family = with_mutex(rig.hid.clone(), &rig.guard);
    let id = "hydro-platinum:SER123";
    family.permit(Some(&[(id.to_owned(), true)].into()));
    let dev = family.open(id, &Options::new(), &limit()).unwrap().unwrap();
    for serial in [None, Some(" ".into()), Some("SER123".into()), None] {
        rig.hid.infos.lock().unwrap()[0].serial = serial;
        let found = family.find().unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, id);
        assert_eq!(rig.opens(), 1);
    }
    dev.close();
    let again = family.open(id, &Options::new(), &limit()).unwrap().unwrap();
    assert_eq!(again.identity().id, id);
    again.read(&limit()).unwrap();
    again.close();
    rig.hid.infos.lock().unwrap()[0].serial = Some("OTHER".into());
    assert_eq!(family.find().unwrap()[0].id, "hydro-platinum:OTHER");
    assert!(family.open(id, &Options::new(), &limit()).unwrap().is_none());
}

#[test]
fn identical_serialless_coolers_keep_their_ids_across_enumerations_and_restarts() {
    let rig = Rig::new(0x0c20);
    let mut infos = rig.hid.infos.lock().unwrap();
    let mut other = infos[0].clone();
    other.path.push_str(&"long location/".repeat(100));
    infos.push(other);
    drop(infos);
    let found = rig.family.find().unwrap();
    assert_ne!(found[0].id, found[1].id);
    assert!(found[0].id.starts_with("hydro-platinum:0C20-"));
    assert!(found.iter().all(|f| f.id.len() < 50 && !f.id.contains(['/', '\\']) && !f.id.contains("private")));
    rig.hid.infos.lock().unwrap().reverse();
    let other = with_mutex(rig.hid.clone(), &rig.guard);
    let mut reversed = other.find().unwrap();
    reversed.reverse();
    assert_eq!(found, reversed);
    assert_eq!(rig.opens(), 0);
}

#[test]
fn liquidctl_h115i_real_status_reports() {
    for (s, temp, rpms, duties) in [
        (
            "ff08110f0001002c1e0000aee803aed10700aee803aece0701aa0000aa9c09000000000000000000000000000000000000000000000000000000000000000010",
            30.0 + 44.0 / 255.0,
            [2460, 2001, 1998],
            [67, 68, 68],
        ),
        (
            "ff40110f009e14011b0102ffe8037e6a0502ffe8037e6d0501aa0000aa3509010000000000000000000000000000000000000000000000000000000000000098",
            27.0 + 1.0 / 255.0,
            [2357, 1386, 1389],
            [67, 49, 49],
        ),
    ] {
        let data: protocol::Packet = hex(s).try_into().unwrap();
        assert_eq!(check(&data[1..]), 0);
        let mut report = vec![0];
        report.extend(data);
        assert!(protocol::is_reply(&report));
        assert_eq!(cooling::firmware(&data).unwrap(), "1.1.15");
        let status = cooling::reading(&data, 2, true);
        assert_eq!(status.coolant, Some(temp));
        assert!(status.channels.iter().map(|c| c.rpm).eq(rpms.map(Some)));
        assert!(status.channels.iter().map(|c| c.duty).eq(duties.map(Some)));
    }
}

#[test]
fn h150i_reads_each_fan_and_programs_the_third_first() {
    let rig = Rig::new(0x0c22);
    let dev = rig.open().unwrap();
    let mut profile = rules(3);
    profile.insert(1, curve(&[(20.0, 0), (55.0, 100)]));
    profile.insert(2, curve(&[(30.0, 20), (50.0, 80), (60.0, 100)]));
    rig.clear();
    dev.self_driving().unwrap().set_rules(&profile, &limit()).unwrap();
    assert_eq!(rig.commands(), [(3, 0x14), (0, 0x14)]);
    let sent = rig.sends();
    assert_eq!(sent[0][23], 0xff);
    assert_eq!(sent[1][23], 1);
    assert_eq!(&sent[0][30..44], &[20, 26, 30, 128, 50, 243, 60, 255, 60, 255, 60, 255, 60, 255]);
    assert_eq!(&sent[1][30..44], &[20, 0, 55, 255, 60, 255, 60, 255, 60, 255, 60, 255, 60, 255]);
    assert_eq!(&sent[1][44..58], &[30, 51, 50, 204, 60, 255, 60, 255, 60, 255, 60, 255, 60, 255]);
    let status = dev.read(&limit()).unwrap();
    assert_eq!(status.coolant, Some(30.0 + 229.0 / 255.0));
    assert!(status.channels.iter().map(|ch| ch.rpm.unwrap()).eq([2702, 1499, 1512, 1777]));
    assert!(status.channels.iter().map(|ch| ch.duty.unwrap()).eq([67, 10, 20, 30]));
    assert!(status.broken.is_none() && status.others.is_empty() && status.probe.is_none());
}

#[test]
fn a_fixed_fan_rule_is_safe_at_sixty_and_a_pump_curve_uses_extreme() {
    let rig = Rig::new(0x0c18);
    let dev = rig.open().unwrap();
    let mut profile = rules(2);
    profile.insert(0, curve(&[(20.0, 50), (45.0, 60), (60.0, 100)]));
    profile.insert(1, OwnRule::Fixed(42));
    profile.insert(2, OwnRule::Fixed(0));
    rig.clear();
    dev.self_driving().unwrap().set_rules(&profile, &limit()).unwrap();
    let packet = rig.sends()[0];
    assert_eq!((packet[11], packet[17], packet[23]), (0, 0, 2));
    assert_eq!(&packet[30..36], &[0, 108, 59, 108, 60, 255]);
    assert_eq!(&packet[44..50], &[0, 0, 59, 0, 60, 255]);
    let before = rig.sends();
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
    assert!(dev.read(&limit()).is_err());
    assert!(dev.set_duties(&duties(2, 100), &limit()).is_err());
    assert!(dev.self_driving().unwrap().set_rules(&profile, &limit()).is_err());
    assert_eq!(rig.sends(), before);
}

#[test]
fn fractional_temperatures_move_rises_earlier_and_keep_the_higher_duty() {
    let rig = Rig::new(0x0c17);
    let dev = rig.open().unwrap();
    let mut profile = rules(2);
    profile.insert(1, curve(&[(15.9, 5), (30.1, 10), (30.8, 20), (40.8, 40), (51.7, 50), (55.2, 60), (59.9, 100)]));
    dev.self_driving().unwrap().set_rules(&profile, &limit()).unwrap();
    assert_eq!(&rig.sends().last().unwrap()[30..44], &[15, 13, 30, 51, 40, 102, 51, 128, 55, 153, 59, 255, 60, 255]);
}

#[test]
fn a_fan_is_never_slower_than_its_curve_and_reads_back_as_the_same_percentage() {
    let rig = Rig::new(0x0c17);
    let dev = rig.open().unwrap();
    for percent in (0..100).step_by(3) {
        let mut profile = rules(2);
        profile.insert(1, curve(&[(20.0, percent), (30.0, percent + 1), (60.0, 100)]));
        dev.self_driving().unwrap().set_rules(&profile, &limit()).unwrap();
        let sent = rig.sends();
        let packet = sent.last().unwrap();
        for (byte, percent) in [(packet[31], percent), (packet[33], percent + 1)] {
            assert!(u32::from(byte) * 100 >= u32::from(percent) * 255, "{byte} is less than {percent}%");
            let mut status = protocol::Packet::from([0; 64]);
            status[14] = byte;
            assert_eq!(cooling::reading(&status, 2, false).channels[1].duty, Some(percent));
        }
    }
}

#[test]
fn real_pump_modes_round_up_and_return_the_held_step() {
    let rig = Rig::new(0x0c21);
    let dev = rig.open().unwrap();
    for (requested, mode, held) in [(50, 0, 50), (51, 1, 67), (67, 1, 67), (68, 2, 100), (100, 2, 100)] {
        let result = dev.set_duties(&duties(2, requested), &limit()).unwrap();
        assert_eq!(result, duties(2, held));
        assert_eq!(rig.sends().last().unwrap()[23], mode);
        assert_eq!(dev.read(&limit()).unwrap().channels[0].duty, Some(held));
    }
}

#[test]
fn pump_feedback_uses_the_reported_mode_while_ramping_and_preserves_an_unsafe_ratio() {
    let rig = Rig::new(0x0c21);
    let dev = rig.open().unwrap();
    for (mode, ratio, expected) in [(2, 197, Some(100)), (2, 102, Some(40)), (1, 201, Some(67)), (3, 170, None)] {
        rig.device.intercept(move |_, _, reply| {
            reply[25] = mode;
            reply[29] = ratio;
            seal(reply);
        });
        let pump = &dev.read(&limit()).unwrap().channels[0];
        assert_eq!(pump.duty, expected);
        assert_eq!(pump.rpm, Some(2702));
        dev.set_mode(DeviceMode::Software, &limit()).unwrap();
    }
}

#[test]
fn all_unsafe_or_incomplete_programs_and_duties_are_rejected_before_any_packet() {
    let rig = Rig::new(0x0c22);
    let dev = rig.open().unwrap();
    let driver = dev.self_driving().unwrap();
    rig.clear();
    for (channel, rule) in [
        (0, OwnRule::Fixed(49)),
        (0, OwnRule::Fixed(101)),
        (3, OwnRule::Fixed(101)),
        (0, curve(&[(10.0, 49), (30.0, 100)])),
        (1, curve(&[(25.0, 50), (26.0, 49), (60.0, 100)])),
        (1, curve(&[(61.0, 100)])),
        (3, curve(&[(0.0, 50), (60.0, 99)])),
        (1, curve(&[(50.0, 50), (25.0, 100)])),
        (3, curve(&[(30.0, 50), (30.0, 100)])),
        (3, curve(&[(20.0, 101), (50.0, 100)])),
        (3, curve(&[])),
        (3, curve(&[(f64::NAN, 100)])),
        (2, curve(&[(f64::INFINITY, 100)])),
        (2, curve(&[(-1.0, 100)])),
        (1, curve(&[(0.0, 0), (1.0, 0), (2.0, 0), (3.0, 0), (4.0, 0), (5.0, 0), (6.0, 0), (7.0, 100)])),
    ] {
        let mut profile = rules(3);
        profile.insert(channel, rule);
        assert_eq!(driver.set_rules(&profile, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
    for i in 0..=3 {
        let mut profile = rules(3);
        profile.remove(&i);
        assert_eq!(driver.set_rules(&profile, &limit()).unwrap_err().fault, Fault::NotAllowed);
        profile.insert(4, OwnRule::Fixed(100));
        assert_eq!(driver.set_rules(&profile, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
    for request in [
        Duties::new(),
        duties(2, 100),
        duties(3, 49),
        duties(3, 101),
        duties(4, 100),
        [(0, 100), (1, 100), (2, 100), (3, 99)].into(),
        [(0, 100), (1, 100), (2, 100), (4, 100)].into(),
    ] {
        assert_eq!(dev.set_duties(&request, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
    assert!(rig.sends().is_empty());
}

#[test]
fn packet_counter_wrap_keeps_a_matching_program_but_cannot_hide_a_change() {
    for changed in [false, true] {
        let rig = Rig::new(0x0c37);
        let dev = rig.open().unwrap();
        dev.self_driving().unwrap().set_rules(&rules(3), &limit()).unwrap();
        rig.device.state.lock().unwrap().count = u16::MAX - 2;
        assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
        dev.clone().lights().unwrap().show(&[Rgb::WHITE; 16], &limit()).unwrap();
        if changed {
            rig.device.state.lock().unwrap().pump = 0;
        }
        rig.clear();
        assert_eq!(dev.mode(&limit()).unwrap(), if changed { DeviceMode::Onboard } else { DeviceMode::Software });
        assert_eq!(rig.commands(), [(0, 255)]);
    }
}

#[test]
fn an_unfamiliar_layout_keeps_its_rules_and_still_detects_a_counter_reset() {
    let rig = Rig::new(0x0c36);
    let different_layout = |_: &Fake, q: &protocol::Packet, r: &mut Vec<u8>| {
        if q[2] == 0xff {
            // This controller puts unrelated values where the H115i reports
            // fan and pump modes. The measured duties are still in place.
            r[11] = 4;
            r[18] = 7;
            r[25] = 0xfe;
            seal(r);
        }
    };
    rig.device.intercept(different_layout);
    let dev = rig.open().unwrap();
    assert_eq!(rig.commands(), [(0, 255), (0, 20), (0, 255), (0, 255)]);
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
    assert_eq!(dev.read(&limit()).unwrap().channels[0].duty, Some(100));
    rig.clear();
    dev.self_driving().unwrap().set_rules(&rules(2), &limit()).unwrap();
    for _ in 0..4 {
        assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
        let sample = dev.read(&limit()).unwrap();
        assert!(sample.channels.iter().map(|c| c.duty).eq([Some(67), Some(10), Some(20)]));
    }
    assert_eq!(rig.commands().iter().filter(|p| p.1 == 20).count(), 1);
    rig.device.state.lock().unwrap().count = 0;
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
    dev.set_mode(DeviceMode::Software, &limit()).unwrap();
    dev.self_driving().unwrap().set_rules(&rules(2), &limit()).unwrap();
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);

    // Calibrate again on a new connection to the same path.
    dev.close();
    rig.device.intercept(|_, _, _| {});
    let next = rig.open().unwrap();
    rig.device.state.lock().unwrap().pump = 0;
    assert_eq!(next.mode(&limit()).unwrap(), DeviceMode::Onboard);
}

#[test]
fn one_lagging_status_does_not_disable_detection_of_later_setting_changes() {
    let rig = Rig::new(0x0c17);
    rig.device.intercept(|fake, _, r| {
        if fake.state.lock().unwrap().sent.len() == 3 {
            r[11] = 0;
            r[18] = 0;
            r[25] = 1;
            seal(r);
        }
    });
    let dev = rig.open().unwrap();
    assert_eq!(rig.commands(), [(0, 255), (0, 20), (0, 255), (0, 255)]);
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
    dev.self_driving().unwrap().set_rules(&rules(2), &limit()).unwrap();
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
    rig.device.state.lock().unwrap().fans[0] = 2;
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
}

#[test]
fn mode_detects_a_reset_or_changed_settings_and_requires_a_new_installation() {
    for cause in 0..3 {
        let rig = Rig::new(0x0c22);
        let dev = rig.open().unwrap();
        dev.self_driving().unwrap().set_rules(&rules(3), &limit()).unwrap();
        assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
        {
            let mut s = rig.device.state.lock().unwrap();
            match cause {
                0 => s.count = 0,
                1 => s.pump = 0,
                _ => s.fans[1] = 2,
            }
        }
        assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
        rig.clear();
        dev.set_mode(DeviceMode::Software, &limit()).unwrap();
        assert_eq!(rig.commands(), [(0, 255), (3, 20), (0, 20)]);
        assert!(dev.read(&limit()).unwrap().channels.iter().all(|c| c.duty == Some(100)));
    }
}
