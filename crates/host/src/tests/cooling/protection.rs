// SPDX-License-Identifier: GPL-3.0-or-later
//! Safety across independent loops and temperature-only meters.
use super::*;

fn real_controller(r: &mut Rig) {
    r.cooling = Some(Cooling::new(
        0,
        found("board-secret"),
        r.hub.clone(),
        r.host.guard.clone(),
        r.both.clone(),
        Box::new(nocue_engine::Controller::new()),
        Arc::new(nocue_engine::Catalog),
    ));
    r.board.has_coolant.store(false, SeqCst);
    r.board.temp(None);
}

fn block(r: &Rig, coolant: f64) {
    let device = r.hub.missing(DeviceKind::Accessory, "xc7:block", "XC7");
    let list = vec![("coolant".into(), "Coolant".into(), SensorKind::Temperature, Some(coolant))];
    lock(&r.hub.meters).insert("xc7:block".into(), (device, Readings { at: r.clock.now(), list }));
    r.hub.gather();
}

#[test]
fn a_meter_can_trip_every_controller_and_only_its_own_reading_can_clear_it() {
    for has_coolant in [true, false] {
        let mut r = Rig::new();
        r.board.has_coolant.store(has_coolant, SeqCst);
        neighbour(&r, "cooler", Some(31.));
        block(&r, 58.);
        r.tick();
        r.full();
        assert!(r.has_alert("coolant-elsewhere"));
        let sensors = lock(&r.engine.seen).last().unwrap().clone();
        assert_eq!(sensors.get("xc7:block/coolant"), Some(58.));
        assert_eq!(sensors.get(ids::COOLANT), Some(if has_coolant { 30. } else { 58. }));
        block(&r, 51.);
        r.tick();
        assert!(r.has_alert("coolant-elsewhere"));
        block(&r, 50.);
        r.tick();
        assert!(!r.has_alert("coolant-elsewhere"));
    }
}

#[test]
fn borrowed_heat_expires_even_with_the_real_controller() {
    let mut r = Rig::new();
    real_controller(&mut r);
    block(&r, 60.);
    r.tick();
    r.full();
    lock(&r.hub.meters).clear();
    for _ in 0..59 {
        neighbour(&r, "other", Some(30.));
        r.tick();
        r.full();
    }
    assert!(r.has_alert("coolant-elsewhere"));
    neighbour(&r, "other", Some(30.));
    r.tick();
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
    assert!(!r.has_alert("coolant-elsewhere"));
    assert!(r.has_alert("sensor-fallback"));
}

#[test]
fn another_cooler_cannot_silently_hide_a_missing_warm_loop() {
    let mut r = Rig::new();
    real_controller(&mut r);
    for second in 0..=90 {
        let mut chips = crate::telemetry::Sample::default();
        chips.sensors.at = r.clock.now();
        chips.sensors.values.insert(ids::CPU_TEMPERATURE.into(), 85.);
        *lock(&r.hub.external) = Arc::new(chips);
        neighbour(&r, "radiator", (second == 0).then_some(46.));
        neighbour(&r, "hub", Some(31.));
        r.tick();
        if [10, 60, 90].contains(&second) {
            assert!(r.has_alert("sensor-fallback"), "no warning after {second} seconds");
        }
    }
    neighbour(&r, "radiator", Some(35.));
    r.tick();
    assert!(!r.has_alert("sensor-fallback"));
}

#[test]
fn late_or_broken_samples_are_alarms_only() {
    for late in [false, true] {
        let mut r = Rig::new();
        if late {
            let clock = r.clock.clone();
            r.board.temp(Some(59.));
            r.board.on(move |op, _| {
                if op == "read" {
                    clock.advance(2000);
                }
                Ok(())
            });
        } else {
            breaks_off(&r, Some(59.), None);
        }
        r.tick();
        assert!(r.has_alert("coolant-critical"));
        let sample = r.hub.sample("other", false, &Readings::default());
        assert_eq!(sample.hot_limits.get("board-secret"), Some(&55.));
        assert_eq!(sample.sensors.get(ids::COOLANT), None);
        assert_eq!(sample.sensors.get("board-secret/coolant"), None);
        r.clock.advance(3000);
        assert!(r.hub.sample("other", false, &Readings::default()).hot_limits.is_empty());
    }
}

#[test]
fn an_unopened_or_silent_device_cannot_mask_an_available_temperature() {
    let mut r = Rig::new();
    r.disconnect();
    r.tick();
    neighbour(&r, "working", Some(34.));
    assert_eq!(r.hub.sensors().sensors.get(ids::COOLANT), Some(34.));
    neighbour(&r, "board-secret", None);
    assert_eq!(r.hub.sensors().sensors.get(ids::COOLANT), Some(34.));
}

#[test]
fn revoking_control_retires_stale_alarms_but_keeps_a_failed_handback() {
    let mut r = Rig::new();
    r.board.pump(Some(0));
    r.board.temp(Some(58.));
    r.passes(20);
    assert!(r.has_alert("pump-stopped") && r.has_alert("coolant-critical"));
    r.rescue.fails.store(true, SeqCst);
    Arc::make_mut(&mut lock(&r.hub.settings).config).devices.entry("board-secret".into()).or_default().control = Some(false);
    r.tick();
    assert!(r.has_alert("release-failed"));
    assert!(!r.has_alert("pump-stopped") && !r.has_alert("coolant-critical"));
}

#[test]
fn an_unidentified_fan_port_is_watched_for_a_stopped_pump() {
    for (rpm, alarm) in [(0, true), (280, false)] {
        let mut r = Rig::new();
        let mut board = Board::new(r.trace.clone());
        Arc::get_mut(&mut board).unwrap().channels[0].kind = ChannelKind::Fan;
        board.unidentified.store(true, SeqCst);
        board.has_coolant.store(false, SeqCst);
        board.pump(Some(rpm));
        *lock(&r.plug.0) = Some(board);
        r.passes(25);
        assert_eq!(r.has_alert("pump-stopped"), alarm);
    }
}

#[test]
fn rest_starts_only_when_a_temporarily_missing_device_confirms() {
    let mut r = ignored();
    r.rescue.missing.store(true, SeqCst);
    r.passes(6);
    assert!(r.has_alert("cooler-ignored"));
    r.passes(65);
    assert_eq!(r.trace.count("software"), 1);
    r.rescue.missing.store(false, SeqCst);
    r.board.wrong.store(0, SeqCst);
    r.passes(60);
    assert_eq!(r.trace.count("software"), 1);
    r.tick();
    assert_eq!(r.trace.count("software"), 2);
    assert!(!r.has_alert("cooler-ignored"));
}

#[test]
fn a_partial_alarm_reaches_a_case_controller_even_if_the_limit_changes() {
    let mut r = Rig::new();
    r.board.has_coolant.store(false, SeqCst);
    r.hub.hot("other", 48.);
    r.tick();
    r.full();
    assert!(r.has_alert("coolant-elsewhere"));
    neighbour(&r, "other", Some(46.));
    r.tick();
    r.full();
    assert!(r.has_alert("coolant-elsewhere"));
    neighbour(&r, "other", Some(43.));
    r.tick();
    assert!(!r.has_alert("coolant-elsewhere"));
}

#[test]
fn an_acknowledged_removal_stays_absent_until_the_next_scan() {
    let mut r = Rig::new();
    let mut fleet = r.fleet(vec![r.both.clone()]);
    let mut loops = fleet.newcomers();
    r.cooling = loops.pop();
    assert!(r.hub.consent.pending("board-secret"));
    r.disconnect();
    assert!(r.hub.consent.forget_absent("board-secret", &*r.hub.log));
    r.tick();
    assert!(!r.trace.has("connect"));
    assert!(r.state().devices.is_empty());
    let returned = r.reconnect();
    r.tick();
    assert!(!r.trace.has("connect"));
    assert!(fleet.newcomers().is_empty(), "the original loop is still there");
    r.tick();
    assert!(r.hub.consent.pending("board-secret"));
    assert!(returned.software.load(SeqCst));
}
