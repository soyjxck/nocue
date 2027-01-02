// SPDX-License-Identifier: GPL-3.0-or-later
// Firmware, fan and probe maps and readings from liquidctl tests/test_commander_pro.py, GPL-3.0-or-later.
use super::fake::*;
use nocue_core::{
    color::Rgb,
    device::{ChannelKind, CoolerRescue, DeviceMode, Duties, Family, Fault, Handback, Which},
    option::{OptionValue, Options},
    sensor::SensorKind,
};
use std::sync::{Arc, atomic::Ordering};

#[test]
fn both_models_are_silent_even_for_rescue_until_permitted() {
    for pid in [0x0c10, 0x1d00] {
        let rig = Rig::new(pid);
        assert!(rig.nodes.find().unwrap().is_empty());
        let found = rig.commanders.find().unwrap();
        assert_eq!(found.len(), 1);
        assert!(!found[0].is_tested);
        assert_eq!(rig.commanders.open(&found[0].id, &Options::new(), &limit()).err().unwrap().fault, Fault::NotAllowed);
        rig.commanders.hand_back(Which::All, &limit());
        assert!(rig.hid.handles.lock().unwrap().is_empty());
        let dev = rig.cooler(&Options::new());
        assert_eq!(dev.identity().id, found[0].id);
        assert_eq!(dev.identity().name, found[0].name);
        assert!(!dev.identity().is_tested);
        assert!(!dev.has_coolant());
        let lights = dev.clone().lights().unwrap();
        assert_eq!(lights.identity(), dev.identity());
        assert!(lights.zones().is_empty());
        lights.show(&[], &limit()).unwrap();
        assert_eq!(rig.hid.handles.lock().unwrap().len(), 1);
        assert_eq!(rig.first().commands(), [0x02, 0x20, 0x23, 0x23, 0x23, 0x22, 0x22, 0x22]);
    }
}

#[test]
fn commander_packets_fit_both_documented_output_lengths() {
    for length in [64, 65] {
        let rig = Rig::new(0x0c10);
        rig.hid.infos.lock().unwrap()[0].output_len = length;
        let dev = rig.cooler(&options(1, "ql", 6));
        let lights = dev.clone().lights().unwrap();
        lights.show(&[Rgb::WHITE; 204], &limit()).unwrap();
        assert!(dev.read(&limit()).unwrap().probe.is_some());
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        assert_eq!(rig.first().sent().last().unwrap(), &[0x38, 0, 1]);
    }
}

#[test]
fn captured_firmware_dc_pwm_three_probes_and_rails() {
    let rig = Rig::new(0x0c10);
    let dev = rig.cooler(&Options::new());
    assert_eq!(dev.identity().firmware.as_deref(), Some("0.9.212"));
    assert!(dev.channels().iter().map(|c| (c.index, c.key.as_str(), c.tells_duty)).eq([(1, "1", false), (2, "2", false), (3, "3", true)]));
    assert_eq!(
        rig.first().sent(),
        [vec![2], vec![0x20], vec![0x23, 0, 100], vec![0x23, 1, 100], vec![0x23, 2, 100], vec![0x22, 0], vec![0x22, 1], vec![0x22, 2]]
    );
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
    rig.first().clear();
    let read = dev.read(&limit()).unwrap();
    assert_eq!(read.probe, Some(26.91));
    assert!(read.coolant.is_none() && read.broken.is_none());
    assert!(read.channels.iter().map(|c| c.rpm).eq([Some(940), Some(939), Some(987)]));
    assert!(read.channels.iter().map(|c| c.duty).eq([None, None, Some(100)]));
    assert!(read.others.iter().map(|s| (s.id.as_str(), s.value)).eq([
        ("probe1", 26.91),
        ("probe2", 29.22),
        ("probe4", 25.74),
        ("12v", 12.066),
        ("5v", 4.965),
        ("3v3", 3.359)
    ]));
    assert_eq!(
        rig.first().sent(),
        [
            vec![0x10],
            vec![0x11, 0],
            vec![0x11, 1],
            vec![0x11, 3],
            vec![0x20],
            vec![0x21, 0],
            vec![0x21, 1],
            vec![0x21, 2],
            vec![0x22, 2],
            vec![0x12, 0],
            vec![0x12, 1],
            vec![0x12, 2]
        ]
    );
}

#[test]
fn three_pin_fixed_duty_is_checked_whenever_the_controller_reports_it() {
    let rig = Rig::new(0x0c10);
    let controller = rig.hid.controller.clone();
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |_, q, r| {
        if q[..2] == [0x22, 0] {
            r[1] = 0;
            r[2] = controller.duties.lock().unwrap()[0];
        }
    }));
    let dev = rig.cooler(&Options::new());
    assert!(dev.channels().iter().map(|c| c.tells_duty).eq([true, false, true]));
    dev.set_duties(&duties(73), &limit()).unwrap();
    let read = dev.read(&limit()).unwrap();
    assert!(read.channels.iter().map(|c| c.duty).eq([Some(73), None, Some(73)]));
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    rig.hid.controller.duties.lock().unwrap()[0] = 33;
    assert_eq!(dev.mode(&limit()).unwrap_err().fault, Fault::BadReply);
}

#[test]
fn all_six_fans_four_probes_and_a_signed_temperature() {
    let rig = Rig::new(0x1d00);
    *rig.hid.controller.fans.lock().unwrap() = [2; 6];
    *rig.hid.controller.probes.lock().unwrap() = [1; 4];
    let dev = rig.cooler(&Options::new());
    let read = dev.read(&limit()).unwrap();
    assert_eq!(read.channels.len(), 6);
    assert_eq!(read.channels[3].rpm, Some(0));
    assert!(read.channels.iter().all(|ch| ch.duty == Some(100)));
    assert_eq!(read.others.iter().filter(|s| s.kind == SensorKind::Temperature).count(), 4);
    assert_eq!(read.others[2].value, -1.25);
    *rig.hid.controller.probes.lock().unwrap() = [0, 0, 1, 1];
    let read = dev.read(&limit()).unwrap();
    assert_eq!(read.probe, None);
    assert_eq!(read.others[0].id, "probe3");
    assert_eq!(read.others[0].value, -1.25);
    *rig.hid.controller.probes.lock().unwrap() = [0; 4];
    let read = dev.read(&limit()).unwrap();
    assert_eq!(read.probe, None);
    assert_eq!(read.others.len(), 3);
    *rig.hid.controller.probes.lock().unwrap() = [1; 4];
    assert_eq!(dev.read(&limit()).unwrap().probe, Some(26.91));
}

#[test]
fn stopped_unassigned_ports_are_identified_for_pump_monitoring_before_any_speed_is_seen() {
    for pid in [0x0c10, 0x1d00] {
        for role in [None, Some("unknown"), Some("fan"), Some("pump")] {
            let rig = Rig::new(pid);
            *rig.hid.controller.fans.lock().unwrap() = [0, 0, 0, 2, 0, 0];
            let options = role.map(|s| ("fan4.kind".into(), OptionValue::Choice(s.into()))).into_iter().collect();
            let dev = rig.cooler(&options);
            assert_eq!(dev.is_unidentified_port(4), matches!(role, None | Some("unknown")));
            assert_eq!(dev.channels()[0].kind == ChannelKind::Pump, role == Some("pump"));
            assert!(!dev.is_unidentified_port(0) && !dev.is_unidentified_port(3) && !dev.is_unidentified_port(255));
            assert_eq!(dev.read(&limit()).unwrap().channels[0].rpm, Some(0));
            dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        }
    }
}

#[test]
fn every_combination_of_empty_dc_and_pwm_ports_keeps_pump_protection_and_readback() {
    for pid in [0x0c10, 0x1d00] {
        for mut code in 0..3u16.pow(6) {
            // Enumerate all 729 six-port maps. Give the last occupied port the pump
            // role, so a gap in the wiring can never move its protection to another fan.
            let map: [u8; 6] = std::array::from_fn(|_| {
                let kind = (code % 3) as u8;
                code /= 3;
                kind
            });
            let rig = Rig::new(pid);
            *rig.hid.controller.fans.lock().unwrap() = map;
            let mut options = Options::from([("exitDuty".into(), OptionValue::Number(65))]);
            let mut requested = Duties::new();
            let mut after = [30; 6];
            let mut running = after;
            let pump = map.iter().rposition(|&kind| kind != 0);
            for (slot, kind) in map.into_iter().enumerate() {
                if kind == 0 {
                    continue;
                }
                let port = slot as u8 + 1;
                let is_pump = Some(slot) == pump;
                let role = if is_pump { "pump" } else { "fan" };
                options.insert(format!("fan{port}.kind"), OptionValue::Choice(role.into()));
                running[slot] = if is_pump { 50 } else { port * 7 };
                after[slot] = if is_pump { 100 } else { 65 };
                requested.insert(port, running[slot]);
            }
            let dev = rig.cooler(&options);
            assert_eq!(rig.held(), map.map(|kind| if kind == 0 { 30 } else { 100 }));
            if let Some(slot) = pump {
                let mut invalid = requested.clone();
                invalid.insert(slot as u8 + 1, 49);
                rig.first().clear();
                assert_eq!(dev.set_duties(&invalid, &limit()).unwrap_err().fault, Fault::NotAllowed);
                assert!(rig.first().sent().is_empty());
            }
            assert_eq!(dev.set_duties(&requested, &limit()).unwrap(), requested);
            assert_eq!(rig.held(), running, "{pid:04x} {map:?}");
            let sample = dev.read(&limit()).unwrap();
            assert!(sample.broken.is_none());
            assert_eq!(sample.channels.len(), requested.len());
            for (channel, (&port, &duty)) in sample.channels.iter().zip(&requested) {
                let slot = usize::from(port - 1);
                assert_eq!(channel.index, port);
                assert_eq!(channel.rpm, Some([940, 939, 987, 0, 1570, 4000][slot]));
                assert_eq!(channel.duty, (map[slot] == 2).then_some(duty));
            }
            dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
            assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
            assert_eq!(rig.held(), after, "{pid:04x} {map:?}");
            dev.close();
        }
    }
}

#[test]
fn disconnected_ports_keep_their_numbers_and_invalid_requests_send_nothing() {
    let rig = Rig::new(0x0c10);
    *rig.hid.controller.fans.lock().unwrap() = [0, 1, 0, 0, 0, 2];
    let dev = rig.cooler(&Options::new());
    assert!(dev.channels().iter().map(|f| f.index).eq([2, 6]));
    rig.first().clear();
    for req in [Duties::new(), [(2, 60)].into(), [(1, 60), (2, 50)].into(), [(2, 100), (6, 101)].into(), [(2, 50), (6, 50), (3, 55)].into()]
    {
        assert_eq!(dev.set_duties(&req, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
    assert!(rig.first().sent().is_empty());
    let req = [(2, 67), (6, 80)].into();
    assert_eq!(dev.set_duties(&req, &limit()).unwrap(), req);
    assert_eq!(rig.first().sent(), [vec![0x23, 1, 67], vec![0x23, 5, 80]]);
}

#[test]
fn fan_can_stop_pump_cannot_and_unknown_is_raised_to_fifty() {
    let rig = Rig::new(0x0c10);
    let mut config = Options::new();
    config.insert("fan1.kind".into(), OptionValue::Choice("fan".into()));
    config.insert("fan2.kind".into(), OptionValue::Choice("pump".into()));
    config.insert("fan3.kind".into(), OptionValue::Choice("other".into()));
    let dev = rig.cooler(&config);
    assert_eq!(dev.channels()[1].kind, ChannelKind::Pump);
    assert_eq!(dev.channels()[1].name, "Pump 2");
    assert_eq!(dev.options().iter().filter(|o| o.id.starts_with("fan") && o.reopens && !o.is_kept).count(), 6);
    rig.first().clear();
    assert_eq!(dev.set_duties(&duties(49), &limit()).unwrap_err().fault, Fault::NotAllowed);
    assert!(rig.first().sent().is_empty());
    let known = dev.set_duties(&[(1, 0), (2, 50), (3, 12)].into(), &limit()).unwrap();
    assert_eq!(known, [(1, 0), (2, 50), (3, 50)].into());
    assert_eq!(&rig.held()[..3], &[0, 50, 50]);
    assert!(dev.set_option("fan2.kind", &OptionValue::Choice("fan".into()), &limit()).is_err());
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    assert_eq!(&rig.held()[..3], &[100, 100, 100]);
}

#[test]
fn every_port_can_be_a_pump_and_invalid_settings_never_remove_its_floor() {
    for n in 1..=6 {
        for role in [OptionValue::Number(0), OptionValue::Choice("bad".into()), OptionValue::Choice("pump".into())] {
            let rig = Rig::new(0x0c10);
            *rig.hid.controller.fans.lock().unwrap() = [2; 6];
            let dev = rig.cooler(&[(format!("fan{n}.kind"), role.clone())].into());
            let req = (1..=6).map(|i| (i, 0)).collect();
            let result = dev.set_duties(&req, &limit());
            if role == OptionValue::Choice("pump".into()) {
                assert_eq!(result.unwrap_err().fault, Fault::NotAllowed);
                assert_eq!(rig.held(), [100; 6]);
            } else {
                assert!(result.unwrap().values().all(|&v| v == 50));
                assert_eq!(rig.held(), [50; 6]);
            }
        }
    }
}

#[test]
fn orderly_exit_speed_is_local_only_and_the_pump_stays_at_full_speed() {
    let rig = Rig::new(0x0c10);
    let mut cfg = options(2, "hd", 1);
    cfg.insert("exitDuty".into(), OptionValue::Number(73));
    cfg.insert("fan2.kind".into(), OptionValue::Choice("pump".into()));
    let dev = rig.cooler(&cfg);
    let lights = dev.clone().lights().unwrap();
    let option = dev.options().into_iter().find(|o| o.id == "exitDuty").unwrap();
    assert_eq!(option.usual, OptionValue::Number(100));
    assert_eq!(option.value, OptionValue::Number(73));
    assert!(!option.reopens && !option.is_kept);
    rig.first().clear();
    for invalid in [OptionValue::Number(59), OptionValue::Number(101), OptionValue::Switch(true)] {
        assert_eq!(dev.set_option("exitDuty", &invalid, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
    dev.set_option("exitDuty", &OptionValue::Number(60), &limit()).unwrap();
    assert!(rig.first().sent().is_empty());
    lights.show(&[Rgb::WHITE; 12], &limit()).unwrap();
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    assert_eq!(&rig.held()[..3], &[60, 100, 60]);
    assert_eq!(rig.first().sent().last().unwrap(), &[0x38, 1, 1]);
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
    dev.set_option("exitDuty", &OptionValue::Number(90), &limit()).unwrap();
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
    assert_eq!(&rig.held()[..3], &[60, 100, 60]);
    rig.first().clear();
    lights.show(&[Rgb::WHITE; 12], &limit()).unwrap();
    assert!(dev.read(&limit()).is_err());
    assert!(dev.set_duties(&duties(80), &limit()).is_err());
    assert!(rig.first().sent().is_empty());
    dev.set_mode(DeviceMode::Software, &limit()).unwrap();
    assert_eq!(&rig.held()[..3], &[100, 100, 100]);
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    assert_eq!(&rig.held()[..3], &[90, 100, 90]);
}

#[test]
fn invalid_persisted_exit_settings_default_to_full_speed() {
    for value in [OptionValue::Number(i32::MIN), OptionValue::Number(59), OptionValue::Number(101), OptionValue::Switch(true)] {
        let rig = Rig::new(0x0c10);
        let dev = rig.cooler(&[("exitDuty".into(), value)].into());
        dev.set_duties(&duties(55), &limit()).unwrap();
        assert_eq!(dev.options().iter().find(|o| o.id == "exitDuty").unwrap().value, OptionValue::Number(100));
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        assert_eq!(&rig.held()[..3], &[100; 3]);
    }
}

#[test]
fn a_confirmed_orderly_exit_is_spared_until_distrust() {
    let rig = Rig::new(0x0c10);
    let dev = rig.cooler(&[("exitDuty".into(), OptionValue::Number(60))].into());
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    assert_eq!(&rig.held()[..3], &[60; 3]);
    dev.close();
    rig.first().clear();
    assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Done { rescued: false });
    assert_eq!(rig.hid.handles.lock().unwrap().len(), 1);
    assert!(rig.first().sent().is_empty());
    assert_eq!(&rig.held()[..3], &[60; 3]);

    rig.commanders.distrust();
    assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    assert_eq!(rig.last().sent(), rescue_requests());
    assert_eq!(rig.held(), [100; 6]);
}

#[test]
fn permissions_and_emergency_rescue_ignore_the_orderly_exit_setting() {
    let rig = Rig::new(0x0c10);
    let dev = rig.cooler(&[("exitDuty".into(), OptionValue::Number(65))].into());
    dev.set_duties(&duties(55), &limit()).unwrap();
    assert_eq!(rig.commanders.hand_back(Which::Others, &limit()), Handback::Done { rescued: false });
    assert_eq!(rig.hid.handles.lock().unwrap().len(), 1);
    assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    assert_eq!(rig.held(), [100; 6]);
    assert_eq!(rig.last().sent(), rescue_requests());
    assert!(rig.last().closed.load(Ordering::Acquire));
    assert!(dev.set_duties(&duties(55), &limit()).unwrap_err().is_lost());
}

#[test]
fn an_empty_working_commander_can_still_drive_lights() {
    let rig = Rig::new(0x0c10);
    *rig.hid.controller.fans.lock().unwrap() = [0; 6];
    let dev = rig.cooler(&options(1, "ll", 1));
    assert!(dev.channels().is_empty());
    assert!(dev.read(&limit()).unwrap().channels.is_empty());
    dev.set_duties(&Duties::new(), &limit()).unwrap();
    dev.lights().unwrap().show(&[Rgb::WHITE; 16], &limit()).unwrap();
    assert!(!rig.first().commands().contains(&0x23));
}
