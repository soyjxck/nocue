// SPDX-License-Identifier: GPL-3.0-or-later
//! Exercise the virtual PC through the same pipe used by the desktop.
use super::*;
use nocue_core::{color::Rgb, firmware::FirmwareTarget, ipc::Adjustment, state::DeviceKind};

const MEMORY: &str = "corsair-memory";
const SCREEN: &str = "elite-lcd:FAKE";
const BATTERY: &str = "mouse:FAKE/battery";
const ZONES: [(&str, &str, usize); 5] =
    [(MEMORY, "dimm1", 10), (MEMORY, "dimm2", 10), (MOUSE, "wheel", 1), (MOUSE, "logo", 1), (KEYBOARD, "keys", 75)];

fn stream(id: &str, zone: &str, count: usize) -> Request {
    Request::StreamZone { device_id: id.into(), zone: zone.into(), pixels: vec![Rgb::new(70, 170, 230); count] }
}

fn all_jobs(heard: &Heard) -> bool {
    let jobs = [
        (MEMORY, DeviceKind::Lights, 2, 0, 0),
        (SCREEN, DeviceKind::Screen, 0, 0, 0),
        (MOUSE, DeviceKind::Mouse, 2, 3, 0),
        (KEYBOARD, DeviceKind::Keyboard, 1, 0, 4),
    ];
    jobs.iter().all(|&(id, kind, zones, options, keys)| {
        let mut found = heard.state.devices.iter().filter(|d| d.id == id);
        found.next().is_some_and(|d| {
            d.connected && d.problem.is_none() && (d.kind, d.zones.len(), d.options.len(), d.keys.len()) == (kind, zones, options, keys)
        }) && found.next().is_none()
    }) && heard.state.values.get(BATTERY) == Some(&73.0)
        && heard.state.sensors.iter().filter(|s| s.id == BATTERY).count() == 1
        && heard.state.strangers.iter().any(|s| s.kind == Some(DeviceKind::Accessory) && s.name == "MM700 RGB")
}

fn pump_alarm(heard: &Heard) -> bool {
    heard.state.cooling == CoolingStatus::Critical
        && heard.state.alerts.iter().any(|alert| alert.code == "pump-stopped" && alert.device_id.as_deref() == Some(COOLER))
        && channels(heard, COOLER) == 7
        && heard.state.channels.iter().filter(|c| c.device_id == COOLER).all(|c| c.duty == Some(100) && c.target == Some(100))
}

#[test]
fn a_peripheral_bus_reset_preserves_the_pump_alarm_and_recovers_all_jobs() {
    let mut pc = Pc::new();
    assert_eq!(pc.ask(Request::Hands([(KEYBOARD.to_owned(), ["g1".to_owned()].into())].into())), Response::Done);
    let picture = pc.folder.join("screen.jpg");
    let frame = || std::fs::read(&picture).is_ok_and(|data| data.starts_with(&[0xff, 0xd8]) && data.ends_with(&[0xff, 0xd9]));
    pc.until("all device roles merged and one complete screen frame", |h| all_jobs(h) && frame());
    for (id, zone, count) in ZONES {
        assert_eq!(pc.ask(stream(id, zone, count)), Response::Done);
        assert!(pc.client.call(stream(id, zone, count + 1), None).is_err());
    }

    pc.happens("pump off");
    pc.until("full speed and alarm", pump_alarm);
    for unplug in ["screen out", "mouse out", "keyboard out", "memory out"] {
        pc.happens(unplug);
    }
    pc.until("no stale battery or device roles", |h| {
        [SCREEN, MOUSE, KEYBOARD, MEMORY].iter().all(|id| device(h, id).is_none())
            && !h.state.values.contains_key(BATTERY)
            && h.state.sensors.iter().all(|s| s.id != BATTERY)
    });
    assert!(pump_alarm(&pc.heard()));
    for (id, zone, count) in ZONES {
        assert!(pc.client.call(stream(id, zone, count), None).is_err());
    }
    // The first complete JPEG after reconnection must be newly rendered.
    std::fs::remove_file(&picture).expect("the unplugged virtual screen has released its frame");
    let dual = ScreenConfig { face: ScreenFace::Dual, rotation: 90, ..Default::default() };
    pc.ask(Request::SetScreenOf { device_id: SCREEN.into(), config: Some(dual.clone()) });
    for plug in ["memory in", "keyboard in", "mouse in", "screen in"] {
        pc.happens(plug);
    }
    pc.until("every job and a new screen frame", |h| all_jobs(h) && h.config.screens.get(SCREEN) == Some(&dual) && frame());
    assert!(pump_alarm(&pc.heard()));
    for (id, zone, count) in ZONES {
        assert_eq!(pc.ask(stream(id, zone, count)), Response::Done);
    }
    pc.happens("click g1");
    pc.until("the existing binding still works", |h| {
        h.keys.iter().any(|news| news.device_id == KEYBOARD && news.key == "g1" && news.change == KeyChange::Clicked)
    });
    pc.happens("pump on");
    pc.until("the pump recovers and the alarm clears", |h| {
        h.state.cooling == CoolingStatus::Normal
            && h.state.alerts.iter().all(|alert| alert.code != "pump-stopped")
            && h.state.channels.iter().any(|c| c.device_id == COOLER && c.index == 0 && c.rpm.is_some_and(|rpm| rpm > 0))
            && all_jobs(h)
    });
}

#[test]
fn a_missing_primary_cannot_steal_the_other_controllers_rules_or_sensor_id() {
    let mut pc = Pc::new();
    let allow = |control| Request::SetDevice {
        device_id: UNTRIED.into(),
        config: Some(DeviceConfig { control: Some(control), ..Default::default() }),
    };
    pc.ask(allow(true));
    let rule = |fixed_percent| ChannelRule { fixed_percent, ..Default::default() };
    let profile = CoolingProfile {
        id: "both".into(),
        name: "Both".into(),
        pump: rule(90),
        fans: rule(90),
        overrides: (1..=6).map(|key| (channel_key(UNTRIED, &key.to_string()), rule(65))).collect(),
        ..Default::default()
    };
    pc.ask(Request::SetCooling(CoolingConfig { active_profile_id: "both".into(), profiles: vec![profile], ..Default::default() }));
    let running = |h: &Heard, id: &str, fans| {
        channels(h, id) == 7
            && h.state.channels.iter().filter(|c| c.device_id == id).all(|c| {
                let expected = Some(if c.index == 0 { 90 } else { fans });
                c.duty == expected && c.target == expected
            })
    };
    let primary = format!("{COOLER}/coolant");
    let secondary = format!("{UNTRIED}/coolant");
    let second_ok = |h: &Heard| running(h, UNTRIED, 65) && h.state.values.get(&secondary) == Some(&28.7);
    let both = |h: &Heard| second_ok(h) && running(h, COOLER, 90) && h.state.values.contains_key(&primary);
    pc.until("each controller follows its own settings", both);
    pc.happens("cooler out");
    pc.until("the surviving controller keeps its readings and speeds", |h| {
        channels(h, COOLER) == 0 && !h.state.values.contains_key(&primary) && second_ok(h)
    });
    pc.happens("cooler in");
    pc.until("the returning controller gets its own settings back", both);
    pc.ask(allow(false));
    pc.until("withdrawing consent removes only the second controller's channels and readings", |h| {
        channels(h, UNTRIED) == 0 && !h.state.values.contains_key(&secondary) && running(h, COOLER, 90)
    });
    pc.ask(allow(true));
    pc.until("consent restores the original mappings", both);
}

#[test]
fn reconnecting_a_stalled_pump_before_settings_restore_keeps_the_safety_override() {
    let mut pc = Pc::new();
    pc.happens("pump off");
    pc.until("stalled pump before USB loss", pump_alarm);
    pc.happens("cooler out");
    let rpm = format!("{COOLER}/pump.rpm");
    pc.until("no stale pump telemetry", |h| channels(h, COOLER) == 0 && !h.state.values.contains_key(&rpm));

    // A USB reset is not a pump restart. Require a new reading from the returned device.
    pc.happens("cooler in");
    let stopped = |h: &Heard| pump_alarm(h) && h.state.values.get(&rpm) == Some(&0.0);
    pc.until("still at full speed on the new connection", stopped);
    let restored = CoolingProfile {
        id: "restored".into(),
        name: "Restored".into(),
        pump: ChannelRule { fixed_percent: 75, ..Default::default() },
        fans: ChannelRule { fixed_percent: 35, ..Default::default() },
        ..Default::default()
    };
    pc.ask(Request::Restore(NoCueConfig {
        cooling: CoolingConfig { active_profile_id: restored.id.clone(), profiles: vec![restored], ..Default::default() },
        ..Default::default()
    }));
    pc.until("restored low duties cannot defeat the alarm", |h| h.state.active_profile_id == "restored" && stopped(h));
    pc.happens("pump on");
    pc.until("a positive RPM reading starts a gradual return from full speed", |h| {
        h.state.cooling == CoolingStatus::Normal
            && h.state.active_profile_id == "restored"
            && h.state.values.get(&rpm).is_some_and(|&value| value > 0.0)
            && h.state.alerts.iter().all(|alert| alert.code != "pump-stopped")
            && channels(h, COOLER) == 7
            && h.state.channels.iter().filter(|c| c.device_id == COOLER).all(|c| matches!(c.target, Some(90..=99)))
    });
}

#[test]
fn simulated_devices_cannot_be_reserved_for_firmware_even_by_a_matching_model_name() {
    let mut pc = Pc::new();
    pc.until("all keyboard and mouse roles", all_jobs);
    pc.happens("pump off");
    pc.until("pump alarm", pump_alarm);
    let settings = pc.ask(Request::Config);
    // The virtual K100 has the right name and a plausible serial, but no verified USB controller.
    for (id, pid) in [(KEYBOARD, 0x1B7C), (MOUSE, 0x1BAC), (COOLER, 0x0C32), (UNTRIED, 0x0C1C)] {
        let target = FirmwareTarget { id: id.into(), pid, version: "1.2.3".into() };
        for request in
            [Request::PauseFirmware(target.clone()), Request::ResumeFirmware(target.clone()), Request::ClearFirmwarePause(target)]
        {
            let Err(reason) = pc.client.call(request, None) else { panic!("unexpected firmware permission for {id}") };
            assert!(reason.contains("firmware") && !reason.contains(id), "{reason}");
        }
    }
    assert_eq!(pc.ask(Request::Config), settings);
    pc.ask(Request::Adjust(Adjustment::Profile("quiet".into())));
    pc.until("a profile change cannot cancel emergency cooling", |h| h.state.active_profile_id == "quiet" && pump_alarm(h));
    let h = pc.heard();
    assert!(all_jobs(&h) && h.state.firmware.is_empty());
    assert_eq!(channels(&h, UNTRIED), 0);
    assert!(device(&h, UNTRIED).is_some_and(|d| d.needs_consent));
    pc.happens("pump on");
    pc.until("normal cooling resumes with the chosen settings", |h| {
        h.state.active_profile_id == "quiet" && h.state.cooling == CoolingStatus::Normal && h.state.firmware.is_empty()
    });
}
