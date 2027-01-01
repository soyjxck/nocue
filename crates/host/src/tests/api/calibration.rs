// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

const FAN: &str = "board-secret/1";

fn start(r: &mut Rig) {
    r.tick();
    assert!(r.hub.calibrate(Some(7), Some(FAN.into())).is_ok());
    assert_eq!(r.state().calibrating_fan.as_deref(), Some(FAN));
}

#[test]
fn six_fans_and_a_pump_only_the_requested_fan_changes() {
    let mut r = Rig::new();
    // Use the real controller, driver and captured Commander Core packets through simulated HID.
    let wire = nocue_cooler::fake::Rig::new();
    wire.controller.temp(300);
    let mut fleet = crate::tests::stack::fleet(&r.hub, &r.host.guard, vec![Arc::new(wire.connector)]);
    r.cooling = fleet.newcomers().pop();
    let mut settings = lock(&r.hub.settings);
    let cooling = &mut Arc::make_mut(&mut settings.config).cooling;
    cooling.active_profile_id = "three-plus-three".into();
    let fixed = |fixed_percent| ChannelRule { fixed_percent, ..Default::default() };
    cooling.profiles.push(CoolingProfile {
        id: cooling.active_profile_id.clone(),
        pump: fixed(60),
        fans: fixed(35),
        overrides: (4..=6).map(|i| (format!("commander-core:ABC123/{i}"), fixed(45))).collect(),
        ..Default::default()
    });
    drop(settings);
    let duties = || {
        let packet = wire.controller.payload("duty.read");
        std::array::from_fn::<_, 7, _>(|i| packet[8 + 4 * i])
    };
    r.passes(3);
    assert_eq!(duties(), [60, 35, 35, 35, 45, 45, 45]);
    let fan = "commander-core:ABC123/5";
    r.hub.calibrate(Some(7), Some(fan.into())).unwrap();
    assert!(r.hub.calibrate(Some(7), Some("commander-core:ABC123/2".into())).is_err());
    r.passes(2);
    assert_eq!(duties(), [60, 35, 35, 35, 45, 100, 45]);
    assert_eq!(r.state().calibrating_fan.as_deref(), Some(fan));
    r.hub.calibrate(Some(7), None).unwrap();
    r.tick();
    assert_eq!(duties(), [60, 35, 35, 35, 45, 45, 45]);
}

#[test]
fn an_rpm_rule_is_never_driven_by_a_second_feedback_loop() {
    let mut r = Rig::new();
    r.cooling = Some(Cooling::new(
        0,
        found("board-secret"),
        r.hub.clone(),
        r.host.guard.clone(),
        r.both.clone(),
        Box::new(Controller(r.engine.clone())),
        Arc::new(nocue_engine::Catalog),
    ));
    start(&mut r);
    r.tick();
    let mut settings = lock(&r.hub.settings);
    let cooling = &mut Arc::make_mut(&mut settings.config).cooling;
    cooling.active_profile_id = "rpm".into();
    let rule = ChannelRule { kind: RuleKind::Rpm, target_rpm: Some(900), ..Default::default() };
    cooling.profiles.push(CoolingProfile { id: "rpm".into(), fans: rule, ..Default::default() });
    drop(settings);
    r.tick();
    assert_eq!(r.state().calibrating_fan, None);
    assert!(r.hub.calibrate(Some(7), Some(FAN.into())).is_err());
    assert_eq!(r.board.last()[&1], 35);
}

#[test]
fn active_console_only_one_at_a_time_and_no_setting_is_saved() {
    let mut r = Rig::new();
    let api = api(&r, &Arc::default());
    let config = api.config();
    let request = Request::CalibrateFan { fan: Some(FAN.into()) };
    let cancel = Request::CalibrateFan { fan: None };
    assert!(matches!(api.handle_from(Some(7), request.clone(), None).0, Response::Error(_)));
    r.start();
    until(|| !api.state().channels.is_empty());
    for session in [None, Some(0), Some(8), Some(u32::MAX)] {
        assert!(matches!(api.handle_from(session, request.clone(), None).0, Response::Error(_)));
    }
    for key in ["board-secret/0", "other/1", "board-secret/2", "", "board-secret/1/extra"] {
        let wrong = Request::CalibrateFan { fan: Some(key.into()) };
        assert!(matches!(api.handle_from(Some(7), wrong, None).0, Response::Error(_)));
    }
    assert!(matches!(api.handle_from(Some(7), request.clone(), Some(vec![1])).0, Response::Error(_)));
    assert_eq!(api.handle_from(Some(7), request.clone(), None).0, Response::Done);
    assert!(matches!(api.handle_from(Some(7), request, None).0, Response::Error(_)));
    assert!(matches!(api.handle_from(Some(8), cancel.clone(), None).0, Response::Error(_)));
    assert_eq!(api.state().calibrating_fan.as_deref(), Some(FAN));
    assert_eq!(api.handle_from(Some(7), cancel, None).0, Response::Done);
    assert_eq!(api.state().calibrating_fan, None);
    assert!(Arc::ptr_eq(&config, &api.config()));
}

#[test]
fn eleven_confirmed_seconds_per_level_even_at_the_bottom_and_then_restores_profile() {
    let mut r = Rig::new();
    lock(&r.engine.result).duties.insert(1, 15);
    start(&mut r);
    for duty in (2..=10).rev().map(|n| n * 10) {
        for _ in 0..12 {
            r.tick();
            assert_eq!(r.board.last(), Duties::from([(0, 60), (1, duty)]));
            let state = r.state();
            assert_eq!(state.calibrating_fan.as_deref(), Some(FAN));
            assert_eq!(state.channels[1].target, Some(duty));
        }
    }
    r.tick();
    assert_eq!(r.state().calibrating_fan, None);
    assert_eq!(r.board.last(), Duties::from([(0, 60), (1, 15)]));
}

#[test]
fn the_profile_always_wins_if_it_asks_for_more_and_cancel_takes_effect_next_pass() {
    let mut r = Rig::new();
    start(&mut r);
    r.passes(49);
    assert_eq!(r.board.last()[&1], 60);
    lock(&r.engine.result).duties = Duties::from([(0, 80), (1, 87)]);
    r.tick();
    assert_eq!(r.board.last(), Duties::from([(0, 80), (1, 87)]));
    lock(&r.engine.result).duties.insert(1, 35);
    r.tick();
    assert_eq!(r.board.last(), Duties::from([(0, 80), (1, 60)]));
    assert!(r.hub.calibrate(Some(7), None).is_ok());
    r.tick();
    assert_eq!(r.board.last(), Duties::from([(0, 80), (1, 35)]));
}

#[test]
fn a_stall_aborts_and_runs_only_that_fan_at_full_speed_until_it_recovers() {
    let mut r = Rig::new();
    start(&mut r);
    r.passes(36);
    assert!(r.board.last()[&1] < 100);
    lock(&r.board.reading).channels[1].rpm = Some(0);
    r.passes(5);
    assert_eq!(r.board.last(), Duties::from([(0, 60), (1, 100)]));
    assert_eq!(r.state().calibrating_fan, None);
    assert!(r.has_alert("fan-stalled"));
    assert!(r.hub.calibrate(Some(7), Some(FAN.into())).is_err());
    lock(&r.board.reading).channels[1].rpm = Some(700);
    r.tick();
    assert!(!r.has_alert("fan-stalled"));
    assert_eq!(r.board.last()[&1], 35);
}

#[test]
fn untrusted_samples_and_unsafe_cooling_stop_the_sweep_and_prevent_starting_another() {
    for bad in 0..12 {
        let mut r = Rig::new();
        start(&mut r);
        r.tick();
        match bad {
            0 => r.board.temp(Some(50.)),
            1 => r.board.temp(None),
            2 => r.board.pump(Some(0)),
            3 => lock(&r.board.reading).channels[1].rpm = None,
            4 => r.board.unknown.store(true, SeqCst),
            5 => r.board.wrong.store(27, SeqCst),
            6 => r.board.is_self_driving.store(true, SeqCst),
            7 => lock(&r.engine.result).status = CoolingStatus::Failsafe,
            8 => r.board.temp(Some(55.)),
            9 => lock(&r.engine.result).reason = "Sensor missing".into(),
            10 => {
                lock(&r.engine.result).follows.insert(1, ids::GPU_TEMPERATURE.into());
            }
            _ => lock(&r.hub.settings).usable = false,
        }
        r.tick();
        assert_eq!(r.state().calibrating_fan, None, "case {bad}");
        assert!(r.hub.calibrate(Some(7), Some(FAN.into())).is_err(), "case {bad}");
        if matches!(bad, 7 | 8 | 11) {
            r.full();
        }
    }
}

#[test]
fn expiration_session_switch_or_lost_control_cannot_resume_a_sweep() {
    for event in 0..6 {
        let mut r = Rig::new();
        start(&mut r);
        r.tick();
        match event {
            0 => r.clock.advance(3000),
            1 => assert_eq!(lock(&r.hub.calibration).current(r.clock.now(), 8), None),
            2 => r.board.software.store(false, SeqCst),
            3 => {
                r.disconnect();
                r.board.on(|_, _| Err(DeviceError::lost("Gone")));
                r.tick();
                assert_eq!(r.state().calibrating_fan, None);
                r.board.clear();
                r.board = r.reconnect();
                r.clock.advance(10_000);
            }
            4 => {
                let mut settings = lock(&r.hub.settings);
                Arc::make_mut(&mut settings.config).devices.entry("board-secret".into()).or_default().control = Some(false);
                drop(settings);
                r.tick();
                assert_eq!(r.state().calibrating_fan, None);
                Arc::make_mut(&mut lock(&r.hub.settings).config).devices.clear();
            }
            _ => {
                // Twelve seconds at each level plus the confirmation delay would exceed two minutes.
                for _ in 0..60 {
                    r.tick();
                    r.clock.advance(1000);
                }
            }
        }
        r.tick();
        assert_eq!(r.state().calibrating_fan, None, "case {event}");
        assert_eq!(r.board.last().get(&1), Some(&35), "case {event}");
    }
}
