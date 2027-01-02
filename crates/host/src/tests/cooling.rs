// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::telemetry::Readings;
use nocue_core::sensor::SensorKind;

#[test]
fn writes_full_before_any_read_then_skips_redundant_writes() {
    let mut r = Rig::new();
    r.tick();
    assert_eq!(r.trace.all(), ["connect", "software", "full", "read", "target"]);
    assert_eq!(r.board.last(), Duties::from([(0, 60), (1, 35)]));
    r.tick();
    assert_eq!(lock(&r.board.writes).len(), 2);
    let s = r.state();
    assert_eq!(s.values.get(ids::COOLANT), Some(&30.));
    assert_eq!(s.values.get(ids::PUMP_RPM), Some(&2000.));
    assert_eq!(s.values.get(&ids::fan_rpm(1)), Some(&500.));
    let prior = r.light();
    r.board.software.store(false, SeqCst);
    r.tick();
    r.trace.tail(&["confirm", "software", "full", "read", "target"]);
    assert_eq!(r.engine.resets.load(SeqCst), 2);
    assert!(prior.zip(r.light()).is_some_and(|(a, b)| !Arc::ptr_eq(&a, &b)));
}

/// A controller with readback on the pump only.
fn unreported_fan() -> Rig {
    let mut r = Rig::new();
    let mut new = Board::new(r.trace.clone());
    if let Some(board) = Arc::get_mut(&mut new) {
        board.channels[1].tells_duty = false;
    }
    new.unknown.store(true, SeqCst);
    *lock(&r.plug.0) = Some(new.clone());
    r.board = new;
    r
}

#[test]
fn unreported_duty_is_reasserted_on_every_safety_pass() {
    for status in [CoolingStatus::Critical, CoolingStatus::Failsafe] {
        let mut r = unreported_fan();
        r.tick();
        if status == CoolingStatus::Critical {
            r.board.temp(Some(56.));
        } else {
            lock(&r.engine.result).status = status;
        }
        r.tick();
        for _ in 0..12 {
            // The controller acknowledged full speed but the fan stayed slow. Only the pump confirms its duty.
            if let Some(held) = lock(&r.board.writes).last_mut() {
                held.insert(1, 25);
            }
            r.tick();
            r.full();
            assert_eq!(r.state().cooling, status);
        }
        assert!(!r.has_alert("duty-conflict") && !r.has_alert("cooler-ignored"));
    }
}

#[test]
fn unreported_duty_is_refreshed_ten_seconds_after_the_last_write() {
    let mut r = unreported_fan();
    r.tick();
    r.clock.advance(8000);
    r.tick();
    assert_eq!(r.trace.count("target"), 1);
    r.tick();
    assert_eq!(r.trace.count("target"), 2);
    lock(&r.engine.result).duties.insert(1, 44);
    r.tick();
    r.passes(9);
    assert_eq!(r.trace.count("target"), 3);
    r.tick();
    assert_eq!(r.trace.count("target"), 4);
    assert_eq!(r.board.last().get(&1), Some(&44));
}

#[test]
fn confirmed_duties_need_no_periodic_rewrites_even_when_hot() {
    let mut r = Rig::new();
    r.passes(22);
    r.board.temp(Some(56.));
    r.passes(22);
    assert_eq!(r.state().cooling, CoolingStatus::Critical);
    assert_eq!((r.trace.count("target"), r.trace.count("full")), (1, 2));
}

#[test]
fn pump_floor_missing_channels_extra_channels_and_unusable_settings() {
    for d in [
        Duties::from([(0, 49), (1, 40)]),
        Duties::from([(0, 101), (1, 40)]),
        Duties::from([(0, 55), (1, 101)]),
        Duties::from([(0, 55)]),
        Duties::from([(0, 55), (1, 35), (2, 35)]),
        Duties::from([(2, 60), (1, 35)]),
    ] {
        let mut r = Rig::new();
        lock(&r.engine.result).duties = d;
        r.tick();
        r.full();
        assert_eq!(r.state().cooling, CoolingStatus::Failsafe);
    }
    let mut r = Rig::new();
    lock(&r.hub.settings).usable = false;
    r.tick();
    r.full();
}

#[test]
fn critical_trip_has_five_degree_hysteresis_and_keeps_controller_history() {
    let mut r = Rig::new();
    r.engine.history.store(true, SeqCst);
    r.tick();
    assert_eq!(r.board.last().get(&1), Some(&0));
    for t in [Some(55.), Some(60.), Some(53.), None, Some(51.), Some(50.1)] {
        r.board.temp(t);
        r.tick();
        assert_eq!(r.state().cooling, CoolingStatus::Critical);
        r.full();
    }
    r.board.temp(Some(50.));
    r.tick();
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
    assert_eq!(lock(&r.engine.seen).len(), 8);
    assert_eq!(r.board.last().get(&1), Some(&99));
}
#[test]
fn raising_a_profile_limit_does_not_clear_a_hot_trip() {
    let mut r = Rig::new();
    r.board.temp(Some(55.));
    r.tick();
    Arc::make_mut(&mut lock(&r.hub.settings).config).cooling.critical_coolant = 60.;
    r.board.temp(Some(54.));
    r.tick();
    r.full();
}
#[test]
fn controller_failsafe_keeps_reason_and_overrides_low_targets() {
    let mut r = Rig::new();
    lock(&r.engine.result).status = CoolingStatus::Failsafe;
    lock(&r.engine.result).reason = "Check the cable.".into();
    r.tick();
    r.full();
    assert!(r.state().alerts.iter().any(|a| a.message == "Check the cable."));
}
#[test]
fn missing_coolant_twice_then_failsafe_then_recovery() {
    let mut r = Rig::new();
    r.tick();
    r.board.temp(None);
    r.passes(2);
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
    r.board.temp(Some(f64::NAN));
    r.tick();
    r.full();
    assert_eq!(r.state().cooling, CoolingStatus::Failsafe);
    r.board.temp(Some(35.));
    r.tick();
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
}
#[test]
fn mode_changes_do_not_reset_coolant_misses_or_repeat_spinup_grace() {
    let mut r = Rig::new();
    r.board.pump(Some(0));
    r.tick();
    r.clock.advance(9000);
    r.board.temp(None);
    for _ in 0..5 {
        r.board.software.store(false, SeqCst);
        r.tick();
        r.full();
    }
    assert!(r.has_alert("pump-stopped"));
    assert!(r.has_alert("cooling-failsafe"));
}

macro_rules! packets {
    ($name:ident,$op:literal) => {
        #[test]
        fn $name() {
            let mut r = Rig::new();
            r.tick();
            let good = r.board.last();
            lock(&r.engine.result).duties.insert(0, 77);
            r.board.on(|op, _| if op == $op { Err(DeviceError::bad_reply("bad packet")) } else { Ok(()) });
            for n in 1..=2 {
                r.tick();
                assert_eq!(r.board.last(), good);
                assert_eq!(lock(&r.board.writes).len(), 2 + n);
                assert_eq!(r.state().cooling, CoolingStatus::Normal);
                assert!(r.state().alerts.is_empty());
            }
            r.tick();
            r.full();
            assert!(r.has_alert("cooling-failsafe"));
            r.board.clear();
            r.tick();
            assert_eq!(r.board.last().get(&0), Some(&99));
            r.passes(22);
            assert_eq!(r.board.last().get(&0), Some(&77));
        }
    };
}
packets!(lost_mode_holds_two_passes, "mode");
packets!(lost_read_holds_two_passes, "read");

#[test]
fn no_reply_reopens_after_fifteen_passes_and_does_not_accuse_pump() {
    for op in ["mode", "read"] {
        let mut r = Rig::new();
        r.tick();
        r.clock.advance(10000);
        r.board.on(move |name, _| if name == op { Err(DeviceError::timeout("silent")) } else { Ok(()) });
        r.passes(14);
        assert!(!r.has_alert("pump-stopped"));
        assert!(!r.trace.has("dispose"));
        r.full();
        let next = r.reconnect();
        r.tick();
        r.trace.tail(&["full", "onboard", "rescue", "dispose"]);
        r.tick();
        assert!(next.software.load(SeqCst));
        assert_eq!(r.state().cooling, CoolingStatus::Normal);
    }
}
#[test]
fn partial_replies_do_not_trigger_silent_reopen() {
    let mut r = Rig::new();
    r.board.temp(None);
    r.passes(40);
    r.full();
    assert_eq!(r.trace.count("connect"), 1);
}
#[test]
fn cannot_hold_before_first_valid_sample_or_after_reconnect() {
    let mut r = Rig::new();
    r.tick();
    r.board.on(|op, _| if op == "read" { Err(DeviceError::lost("gone")) } else { Ok(()) });
    r.tick();
    let new = r.reconnect();
    new.temp(None);
    r.tick();
    assert_eq!(r.state().cooling, CoolingStatus::Failsafe);
    assert_eq!(new.last().get(&0), Some(&100));
}
#[test]
fn bad_settings_while_holding_go_straight_to_full() {
    let mut r = Rig::new();
    r.tick();
    lock(&r.hub.settings).usable = false;
    r.board.temp(None);
    r.tick();
    r.full();
}
#[test]
fn timeout_is_a_miss_not_a_stop_and_stale_readings_are_never_freshened() {
    let mut r = Rig::new();
    r.tick();
    let clock = r.clock.clone();
    let budget = Arc::new(Mutex::new(Duration::MAX));
    let seen = budget.clone();
    r.board.on(move |op, limit| {
        if op == "read" {
            *lock(&seen) = limit.remaining();
            clock.advance(10450);
        }
        Ok(())
    });
    for _ in 0..3 {
        let before = r.clock.now();
        r.tick();
        assert!(lock(&r.engine.seen).last().is_some_and(|sensors| sensors.at == before && sensors.get(ids::COOLANT).is_none()));
        assert_eq!(r.hub.sensors().sensors.get(ids::COOLANT), None);
    }
    assert!(*lock(&budget) <= ms(2000));
    assert!(!r.trace.has("dispose"));
    r.full();
    r.board.clear();
    r.board.temp(Some(56.));
    r.tick();
    assert!(r.has_alert("coolant-critical"));
}
#[test]
fn good_read_uses_start_time_and_deadline_is_inclusive() {
    let mut r = Rig::new();
    for delay in [1999, 2000] {
        let at = r.clock.now();
        let clock = r.clock.clone();
        r.board.on(move |op, _| {
            if op == "read" {
                clock.advance(delay);
            }
            Ok(())
        });
        r.tick();
        let seen = lock(&r.engine.seen).last().cloned().unwrap();
        assert_eq!(seen.at, at);
        for sensors in [seen, r.hub.sensors().sensors.clone()] {
            assert_eq!(sensors.get(ids::COOLANT).is_some(), delay < 2000);
        }
    }
}
#[test]
fn missing_duty_rewrites_without_conflict_or_loss_of_hot_reply() {
    let mut r = Rig::new();
    r.tick();
    r.board.unknown.store(true, SeqCst);
    r.passes(3);
    assert!(!r.has_alert("duty-conflict"));
    assert_eq!(lock(&r.board.writes).len(), 5);
    r.board.temp(Some(56.));
    r.tick();
    r.full();
    assert!(r.has_alert("coolant-critical"));
}
#[test]
fn different_duty_alerts_only_after_three_consecutive_passes_and_clears() {
    let mut r = Rig::new();
    r.tick();
    r.board.wrong.store(80, SeqCst);
    r.passes(2);
    assert!(!r.has_alert("duty-conflict"));
    r.tick();
    assert_eq!(lock(&r.board.writes).len(), 5);
    assert!(r.has_alert("duty-conflict"));
    r.board.wrong.store(0, SeqCst);
    r.tick();
    assert!(!r.has_alert("duty-conflict"));
}

#[test]
fn no_cooler_backs_off_after_confirmed_handoff() {
    let mut r = Rig::new();
    r.tick();
    r.board.on(|op, _| if op == "read" { Err(DeviceError::lost("gone")) } else { Ok(()) });
    r.tick();
    assert!(r.light().is_none());
    r.disconnect();
    r.passes(2);
    assert_eq!(r.trace.count("connect"), 2);
    r.reconnect();
    r.tick();
    assert_eq!(r.engine.resets.load(SeqCst), 2);
    r.trace.tail(&["connect", "software", "full", "read", "target"]);
}
#[test]
fn pending_release_retries_each_second_after_thirty_seconds_offline() {
    let mut r = Rig::new();
    r.tick();
    r.board.ignore_release.store(true, SeqCst);
    r.rescue.fails.store(true, SeqCst);
    r.board.on(|op, _| if matches!(op, "read" | "full") { Err(DeviceError::lost("gone")) } else { Ok(()) });
    r.disconnect();
    for i in 1..=32 {
        r.tick();
        assert_eq!(r.trace.count("rescue"), i);
        assert!(r.has_alert("release-failed"));
    }
    let dev = r.reconnect();
    dev.temp(None);
    r.tick();
    assert!(dev.software.load(SeqCst));
    assert!(r.has_alert("release-failed"));
    dev.temp(Some(30.));
    r.tick();
    assert!(!r.has_alert("release-failed"));
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
}
#[test]
fn external_sensors_reject_stale_nonfinite_and_spoofed_coolant() {
    let mut r = Rig::new();
    let mut sample = crate::telemetry::Sample::default();
    sample.sensors.values.extend([(ids::CPU_TEMPERATURE.into(), 42.), (ids::COOLANT.into(), 1.), (ids::GPU_POWER.into(), f64::NAN)]);
    *lock(&r.hub.external) = Arc::new(sample);
    r.tick();
    let s = r.state();
    assert_eq!(s.values.get(ids::CPU_TEMPERATURE), Some(&42.));
    assert_eq!(s.values.get(ids::COOLANT), Some(&30.));
    assert!(!s.values.contains_key(ids::GPU_POWER));
    r.clock.advance(1000);
    r.tick();
    assert!(!r.state().values.contains_key(ids::CPU_TEMPERATURE));
}

macro_rules! fault {
    ($name:ident,$op:literal,$lost:literal) => {
        #[test]
        fn $name() {
            let mut r = Rig::new();
            if $op == "mode" {
                r.tick();
            }
            r.board.on(|name, _| {
                if name != $op {
                    Ok(())
                } else if $lost {
                    Err(DeviceError::lost("gone"))
                } else {
                    Err(DeviceError::bad_reply("bad"))
                }
            });
            r.tick();
            if !$lost && matches!($op, "mode" | "read") {
                assert!(!r.trace.has("dispose"));
                assert!(r.state().cooling != CoolingStatus::Disconnected);
            } else {
                assert_eq!(r.state().cooling, CoolingStatus::Disconnected);
                assert!(!r.is_left());
                if $op == "connect" {
                    r.trace.tail(&["rescue"]);
                } else {
                    r.trace.tail(&["onboard", "rescue", "dispose"]);
                }
                r.settles();
            }
        }
    };
}
fault!(failed_connect, "connect", false);
fault!(lost_connect, "connect", true);
fault!(failed_software, "software", false);
fault!(lost_software, "software", true);
fault!(failed_full, "full", false);
fault!(lost_full, "full", true);
fault!(failed_mode, "mode", false);
fault!(lost_mode, "mode", true);
fault!(failed_read, "read", false);
fault!(lost_read, "read", true);
fault!(failed_target, "target", false);
fault!(lost_target, "target", true);

macro_rules! pump {
    ($name:ident,$speed:expr,$code:literal) => {
        #[test]
        fn $name() {
            let mut r = Rig::new();
            r.board.pump($speed);
            r.passes(14);
            let is_alarmed = |r: &Rig| r.has_alert("pump-stopped") || r.has_alert("pump-silent");
            assert!(!is_alarmed(&r));
            assert_eq!(r.board.last().get(&1), Some(&35));
            r.tick();
            assert_eq!(r.state().cooling, CoolingStatus::Critical);
            assert!(r.state().alerts.iter().any(|a| a.code == $code && a.level == AlertLevel::Critical));
            assert!(!r.has_alert("coolant-critical"));
            r.full();
            r.board.pump(Some(500));
            r.passes(4);
            assert!(is_alarmed(&r));
            r.board.pump(Some(0));
            r.tick();
            r.board.pump(Some(500));
            r.passes(4);
            assert!(is_alarmed(&r));
            r.tick();
            assert!(!is_alarmed(&r));
            // Down again without a shock, one point a second.
            assert_eq!(r.board.last(), Duties::from([(0, 99), (1, 99)]));
            r.passes(39);
            assert_eq!(r.board.last(), Duties::from([(0, 60), (1, 60)]));
            r.passes(25);
            assert_eq!(r.board.last(), Duties::from([(0, 60), (1, 35)]));
        }
    };
}
pump!(unknown_pump, None, "pump-silent");
pump!(stopped_pump, Some(0), "pump-stopped");
pump!(slow_pump, Some(499), "pump-stopped");

#[test]
fn a_slow_fan_on_an_unidentified_port_keeps_the_pump_floor_without_a_stop_alarm() {
    let mut r = Rig::new();
    r.board.has_coolant.store(false, SeqCst);
    r.board.unidentified.store(true, SeqCst);
    r.board.pump(Some(375));
    lock(&r.engine.result).duties.insert(0, 50);
    r.passes(30);
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
    assert!(!r.has_alert("pump-stopped"));
    assert_eq!(r.board.last().get(&0), Some(&50));
    lock(&r.engine.result).duties.insert(0, 49);
    r.tick();
    r.full();
}

#[test]
fn unidentified_ports_still_alarm_on_zero_or_missing_rpm_and_identified_pumps_on_low_rpm() {
    for (unidentified, rpm, alarm) in [(true, Some(0), "pump-stopped"), (true, None, "pump-silent"), (false, Some(375), "pump-stopped")] {
        let mut r = Rig::new();
        r.board.has_coolant.store(false, SeqCst);
        r.board.unidentified.store(unidentified, SeqCst);
        r.board.pump(rpm);
        r.passes(15);
        assert_eq!(r.state().cooling, CoolingStatus::Critical);
        assert!(r.has_alert(alarm));
        r.full();
    }
}

#[test]
fn pump_zero_without_coolant_or_duty_still_counts() {
    let mut r = Rig::new();
    r.board.pump(Some(0));
    r.board.temp(None);
    r.board.unknown.store(true, SeqCst);
    r.passes(15);
    r.full();
    assert!(r.has_alert("pump-stopped"));
    assert!(!r.has_alert("duty-conflict"));
}
fn lose(r: &mut Rig) {
    let generation = r.light();
    assert!(generation.is_some_and(|g| !g.lost.swap(true, SeqCst)));
    r.tick();
    assert!(!r.board.software.load(SeqCst));
}
#[test]
fn a_cooler_that_keeps_dropping_out_cannot_hide_a_stopped_pump() {
    let mut r = Rig::new();
    r.board.pump(Some(0));
    // Always lost again before ten seconds are over.
    r.passes(8);
    lose(&mut r);
    r.passes(5);
    assert!(!r.has_alert("pump-stopped"));
    r.tick();
    assert!(r.has_alert("pump-stopped"));
}
#[test]
fn a_pump_that_was_seen_turning_gets_time_to_start_again_after_a_reconnect() {
    let mut r = Rig::new();
    r.passes(20);
    lose(&mut r);
    r.board.pump(Some(0));
    r.passes(14);
    assert!(!r.has_alert("pump-stopped"));
    r.tick();
    assert!(r.has_alert("pump-stopped"));
}
#[test]
fn alarms_are_raised_even_if_the_write_that_follows_fails() {
    for hot in [false, true] {
        let mut r = Rig::new();
        r.board.pump(Some(if hot { 2000 } else { 0 }));
        r.passes(14);
        if hot {
            r.board.temp(Some(56.));
        }
        r.board.on(|op, _| if op == "full" { Err(DeviceError::bad_reply("refused")) } else { Ok(()) });
        r.tick();
        assert_eq!(r.state().cooling, CoolingStatus::Disconnected);
        let code = if hot { "coolant-critical" } else { "pump-stopped" };
        assert!(r.has_alert(code), "{code}");
        r.passes(5);
        assert!(r.has_alert(code), "{code}");
    }
}
#[test]
fn a_late_reply_can_raise_an_alarm_but_not_clear_one() {
    let mut r = Rig::new();
    r.passes(12);
    let clock = r.clock.clone();
    let slow = move |op: &str, _: &Limit| {
        if op == "read" {
            clock.advance(2000);
        }
        Ok(())
    };
    r.board.on(slow.clone());
    r.board.temp(Some(56.));
    r.tick();
    r.full();
    assert!(r.has_alert("coolant-critical"));
    r.board.temp(Some(30.));
    r.passes(3);
    assert!(r.has_alert("coolant-critical"), "that was no news to go by");
    r.board.clear();
    r.tick();
    assert!(!r.has_alert("coolant-critical"));

    let mut r = Rig::new();
    r.passes(12);
    let clock = r.clock.clone();
    r.board.on(move |op, _| {
        if op == "read" {
            clock.advance(2000);
        }
        Ok(())
    });
    r.board.pump(Some(0));
    r.passes(4);
    assert!(!r.has_alert("pump-stopped"));
    r.tick();
    assert!(r.has_alert("pump-stopped"));
}
#[test]
fn settings_that_are_only_being_loaded_do_not_cause_a_slow_landing() {
    let mut r = Rig::new();
    lock(&r.hub.settings).usable = false;
    r.passes(3);
    r.full();
    lock(&r.hub.settings).usable = true;
    r.tick();
    assert_eq!(r.board.last().get(&1), Some(&35));
    // Damaged ones are another matter.
    lock(&r.hub.settings).problem = Some(nocue_core::state::Alert::new("config-invalid", AlertLevel::Critical, "Damaged."));
    lock(&r.hub.settings).usable = false;
    r.tick();
    lock(&r.hub.settings).usable = true;
    r.tick();
    assert_eq!(r.board.last().get(&1), Some(&99));
}
#[test]
fn the_landing_goes_on_after_a_reconnect_and_counts_real_seconds() {
    let mut r = Rig::new();
    r.board.temp(Some(56.));
    r.passes(2);
    r.board.temp(Some(40.));
    r.passes(10);
    assert_eq!(r.board.last().get(&1), Some(&90));
    lose(&mut r);
    r.tick();
    let after = r.board.last()[&1];
    assert!((85..90).contains(&after), "{after}");
    r.clock.advance(3000);
    r.tick();
    assert_eq!(r.board.last().get(&1), Some(&(after - 4)));
}
#[test]
fn a_channel_that_is_silent_now_and_then_does_not_hide_a_conflict() {
    let mut r = Rig::new();
    r.tick();
    r.board.wrong.store(80, SeqCst);
    r.passes(2);
    r.board.unknown.store(true, SeqCst);
    r.tick();
    assert!(!r.has_alert("duty-conflict"));
    r.board.unknown.store(false, SeqCst);
    r.tick();
    assert!(r.has_alert("duty-conflict"));
}
#[test]
fn a_pass_with_no_reply_neither_resets_nor_advances_pump_history() {
    let mut r = Rig::new();
    r.board.pump(Some(0));
    r.passes(14);
    r.board.on(|op, _| if op == "read" { Err(DeviceError::timeout("lost")) } else { Ok(()) });
    r.passes(4);
    assert!(!r.has_alert("pump-stopped"));
    r.board.clear();
    r.tick();
    assert!(r.has_alert("pump-stopped"));
}

#[test]
fn status_and_alert_log_transitions_are_not_repeated_each_tick() {
    let mut r = Rig::new();
    r.passes(3);
    r.board.temp(Some(55.));
    r.passes(4);
    r.board.temp(Some(49.));
    r.passes(3);
    let entries = r.log.all();
    assert_eq!(entries.iter().filter(|line| line.starts_with("Cooling Normal")).count(), 2);
    assert_eq!(entries.iter().filter(|line| line.starts_with("Cooling Critical")).count(), 1);
    assert_eq!(entries.iter().filter(|line| line.starts_with("coolant-critical")).count(), 1);
    assert_eq!(entries.iter().filter(|line| line.starts_with("Cleared coolant-critical")).count(), 1);
    assert!(!r.log.recent().contains("board-secret"));
}
#[test]
fn bad_or_disconnected_controller_status_cannot_request_low_duties() {
    for status in [CoolingStatus::Blocked, CoolingStatus::Disconnected] {
        let mut r = Rig::new();
        lock(&r.engine.result).status = status;
        r.tick();
        r.full();
        assert_eq!(r.state().cooling, CoolingStatus::Failsafe);
    }
}
#[test]
fn nonfinite_limit_cannot_disable_full_speed_protection() {
    let mut r = Rig::new();
    Arc::make_mut(&mut lock(&r.hub.settings).config).cooling.critical_coolant = f64::NAN;
    r.tick();
    r.full();
    assert_eq!(r.state().cooling, CoolingStatus::Failsafe);
}
#[test]
fn a_good_pump_sample_resets_a_partial_failure_streak() {
    let mut r = Rig::new();
    r.board.pump(Some(0));
    r.passes(14);
    r.board.pump(Some(500));
    r.tick();
    r.board.pump(Some(0));
    r.passes(4);
    assert!(!r.has_alert("pump-stopped"));
    r.tick();
    assert!(r.has_alert("pump-stopped"));
}
#[test]
fn cancellation_reported_by_a_read_deadline_is_a_miss_while_the_run_is_live() {
    let mut r = Rig::new();
    r.tick();
    r.board.on(|op, _| if op == "read" { Err(DeviceError::stopped()) } else { Ok(()) });
    r.passes(2);
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
    r.tick();
    r.full();
    assert_eq!(r.state().cooling, CoolingStatus::Failsafe);
    assert!(!r.trace.has("dispose"));
}
#[test]
fn a_controller_with_only_lights_and_probes_stays_connected_without_duty_writes() {
    let mut r = Rig::new();
    let mut new = Board::new(r.trace.clone());
    if let Some(board) = Arc::get_mut(&mut new) {
        board.channels.clear();
    }
    new.has_coolant.store(false, SeqCst);
    *lock(&new.reading) = CoolingReading { probe: Some(27.), ..Default::default() };
    *lock(&r.plug.0) = Some(new.clone());
    r.passes(35);
    let state = r.state();
    assert!(state.devices.iter().any(|d| d.connected));
    assert!(state.channels.is_empty() && state.alerts.is_empty());
    assert_eq!(state.values.get(ids::COOLER_PROBE), Some(&27.));
    assert!(r.light().is_some());
    assert!(lock(&new.writes).is_empty());
    assert_eq!(r.trace.count("connect"), 1);

    // A change of port map is still detected by the driver's reads. Reopening starts at full speed.
    lock(&new.reading).broken = Some(DeviceError::lost("A fan appeared."));
    r.tick();
    assert!(r.light().is_none());
    *lock(&r.plug.0) = Some(r.board.clone());
    r.tick();
    r.trace.tail(&["connect", "software", "full", "read", "target"]);
}

#[test]
fn an_empty_map_is_still_invalid_on_a_cooler_with_coolant() {
    let mut r = Rig::new();
    let mut new = Board::new(r.trace.clone());
    if let Some(board) = Arc::get_mut(&mut new) {
        board.channels.clear();
    }
    *lock(&r.plug.0) = Some(new);
    r.tick();
    assert!(!r.trace.has("software") && !r.trace.has("full") && r.light().is_none());
    assert_eq!(r.state().cooling, CoolingStatus::Disconnected);
}

#[test]
fn the_host_refuses_a_channel_map_without_a_pump() {
    let mut r = Rig::new();
    let mut new = Board::new(r.trace.clone());
    if let Some(board) = Arc::get_mut(&mut new) {
        board.channels.retain(|c| c.kind == ChannelKind::Fan);
    }
    *lock(&r.plug.0) = Some(new);
    r.tick();
    assert!(!r.trace.has("software"));
    assert!(!r.trace.has("full"));
    assert_eq!(r.state().cooling, CoolingStatus::Disconnected);
    r.trace.tail(&["onboard", "rescue", "dispose"]);
}
#[test]
fn a_discovered_duplicate_index_cannot_trigger_software_mode() {
    let mut r = Rig::new();
    let mut new = Board::new(r.trace.clone());
    if let Some(board) = Arc::get_mut(&mut new) {
        let name = "duplicate".into();
        board.channels.push(CoolingChannel { index: 1, key: "2".into(), kind: ChannelKind::Fan, name, tells_duty: true });
    }
    *lock(&r.plug.0) = Some(new);
    r.tick();
    assert!(!r.trace.has("software"));
    assert!(!r.trace.has("full"));
    assert_eq!(r.state().cooling, CoolingStatus::Disconnected);
}

/// The last thing that came through before the connection broke.
fn breaks_off(r: &Rig, coolant: Option<f64>, rpm: Option<u16>) {
    let mut reading = lock(&r.board.reading);
    reading.coolant = coolant;
    reading.broken = Some(DeviceError::lost("gone"));
    reading.channels[0].rpm = rpm;
}
#[test]
fn a_reading_that_broke_off_can_raise_an_alarm_and_nothing_else() {
    let mut r = Rig::new();
    r.tick();
    breaks_off(&r, Some(59.), None);
    r.tick();
    assert!(r.has_alert("coolant-critical"));
    assert_eq!(r.state().cooling, CoolingStatus::Disconnected);
    assert!(!r.is_left());
    r.settles();
    // Below the limit, but not five degrees below it.
    lock(&r.board.reading).broken = None;
    r.board.temp(Some(51.));
    r.tick();
    r.full();
    assert!(r.has_alert("coolant-critical"));
    r.board.temp(Some(50.));
    r.tick();
    assert!(!r.has_alert("coolant-critical"));

    // Nobody could ask for the speed of the pump any more, so that says nothing about it. A zero that came through does.
    for (rpm, stopped) in [(None, false), (Some(0), true), (Some(2000), false)] {
        let mut r = Rig::new();
        r.passes(12);
        breaks_off(&r, Some(30.), rpm);
        // It has ten seconds to get going again after the first reconnect, and nobody tries again more than twice a minute after a while.
        r.passes(120);
        assert_eq!(r.has_alert("pump-stopped"), stopped, "{rpm:?}");
    }
}

/// While everything is fine another program may want something else. That says nothing about whether full speed would arrive.
#[test]
fn only_full_speed_that_does_not_arrive_counts_as_ignored() {
    let mut r = Rig::new();
    r.tick();
    r.board.wrong.store(20, SeqCst);
    r.passes(30);
    assert!(r.has_alert("duty-conflict") && !r.has_alert("cooler-ignored"));
    r.board.temp(Some(58.));
    // It is asked for in the first of these passes, and has not arrived in the next five.
    r.passes(5);
    assert!(r.is_left() && !r.has_alert("cooler-ignored"));
    r.tick();
    assert!(!r.is_left() && r.has_alert("cooler-ignored"));
}
fn ignored() -> Rig {
    let mut r = Rig::new();
    r.tick();
    r.board.wrong.store(10, SeqCst);
    r.board.temp(Some(58.));
    r
}
/// It can be reached, but something always goes wrong before the first reading. Each attempt puts it in software mode for a moment.
#[test]
fn a_cooler_that_cannot_be_taken_is_left_alone_after_a_few_attempts() {
    let mut r = Rig::new();
    let works = Arc::<AtomicBool>::default();
    let is_well = works.clone();
    r.board.on(move |op, _| if op == "full" && !is_well.load(SeqCst) { Err(DeviceError::timeout("late")) } else { Ok(()) });
    for _ in 0..60 {
        r.tick();
        r.clock.advance(1000);
    }
    let attempts = r.trace.count("software");
    assert!((5..=10).contains(&attempts), "{attempts} attempts in a minute");
    assert!(!r.is_left() && r.has_alert("cooler-ignored"));
    works.store(true, SeqCst);
    for _ in 0..70 {
        r.tick();
        r.clock.advance(1000);
    }
    assert!(r.is_left() && !r.has_alert("cooler-ignored"));
}

#[test]
fn a_cooler_that_ignores_full_speed_rests_for_a_minute_from_the_moment_it_confirms_that() {
    let mut r = ignored();
    r.board.ignore_release.store(true, SeqCst);
    r.rescue.fails.store(true, SeqCst);
    r.passes(6);
    assert!(r.has_alert("cooler-ignored") && r.has_alert("release-failed") && r.is_left());
    // Nobody takes control of it again before that. It is asked every second.
    r.passes(20);
    assert_eq!((r.trace.count("software"), r.trace.count("rescue")), (1, 21));
    r.rescue.fails.store(false, SeqCst);
    r.board.ignore_release.store(false, SeqCst);
    r.tick();
    assert!(!r.is_left() && !r.has_alert("release-failed"));
    r.passes(59);
    assert_eq!(r.trace.count("software"), 1);
    // Another program comes and goes in that minute.
    r.board.software.store(true, SeqCst);
    r.board.wrong.store(0, SeqCst);
    r.passes(2);
    assert_eq!(r.trace.count("software"), 2);
    assert!(!r.has_alert("cooler-ignored"));
}
#[test]
fn nobody_else_leaves_a_resting_cooler_frozen() {
    let mut r = ignored();
    r.passes(6);
    assert!(!r.is_left() && r.has_alert("cooler-ignored"));
    r.board.software.store(true, SeqCst);
    r.tick();
    assert!(!r.is_left());
}
#[test]
fn a_nap_does_not_end_the_rest() {
    let mut r = ignored();
    r.passes(6);
    let Some(c) = &mut r.cooling else { panic!() };
    c.release();
    c.parked();
    assert!(r.has_alert("cooler-ignored"));
    r.passes(58);
    assert_eq!(r.trace.count("software"), 1);
    r.passes(2);
    assert_eq!(r.trace.count("software"), 2);
}

#[test]
fn a_late_reply_without_a_pump_speed_is_a_bad_sign_and_not_silence() {
    let mut r = Rig::new();
    r.passes(12);
    r.board.pump(None);
    let clock = r.clock.clone();
    r.board.on(move |op, _| {
        if op == "read" {
            clock.advance(2000);
        }
        Ok(())
    });
    r.passes(4);
    assert!(!r.has_alert("pump-silent"));
    r.passes(20);
    assert!(r.has_alert("pump-silent") && !r.trace.has("dispose"));
    r.full();
    // One that is late cannot clear it.
    r.board.pump(Some(2000));
    r.passes(8);
    assert!(r.has_alert("pump-silent"));
}

/// The write that follows fails, and the next minutes are spent looking for the cooler.
#[test]
fn every_warning_is_said_before_the_write_and_stays() {
    let mut r = Rig::new();
    r.tick();
    r.board.temp(None);
    r.passes(2);
    r.board.on(|op, _| if op == "full" { Err(DeviceError::lost("rejected")) } else { Ok(()) });
    r.passes(4);
    assert!(r.has_alert("cooling-failsafe") && !r.is_left());
    assert_eq!(r.state().cooling, CoolingStatus::Disconnected);

    let mut r = Rig::new();
    r.tick();
    r.board.wrong.store(10, SeqCst);
    r.passes(2);
    r.board.on(|op, _| if op == "target" { Err(DeviceError::lost("bad write")) } else { Ok(()) });
    r.tick();
    assert!(r.has_alert("duty-conflict") && !r.is_left());
    // It may be iCUE.
    assert!(r.hub.is_suspicious.load(SeqCst));
    r.board.clear();
    r.board.wrong.store(0, SeqCst);
    r.passes(3);
    assert!(!r.has_alert("duty-conflict"));
}

/// What the user is told must not flicker because one reading is missing.
#[test]
fn a_warning_from_the_controller_stays_while_the_speeds_are_held() {
    let mut r = Rig::new();
    lock(&r.engine.result).reason = "The CPU sensor gives no reading.".into();
    r.tick();
    r.board.temp(None);
    r.passes(2);
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
    assert!(r.has_alert("sensor-fallback"));
}

#[test]
fn nothing_ends_the_landing_early() {
    let fan = |r: &Rig| r.board.last()[&1];
    let hot = || {
        let mut r = Rig::new();
        r.board.temp(Some(56.));
        r.tick();
        r.board.temp(Some(40.));
        r.passes(10);
        assert_eq!(r.board.last(), Duties::from([(0, 90), (1, 90)]));
        r
    };
    // The controller itself asks for the same for a moment, and then for much less.
    let mut r = hot();
    lock(&r.engine.result).duties = Duties::from([(0, 100), (1, 100)]);
    r.passes(2);
    lock(&r.engine.result).duties = Duties::from([(0, 50), (1, 0)]);
    r.tick();
    assert_eq!(r.board.last(), Duties::from([(0, 87), (1, 87)]));
    // Only one of them is above it.
    lock(&r.engine.result).duties = Duties::from([(0, 100), (1, 0)]);
    r.tick();
    assert_eq!(r.board.last(), Duties::from([(0, 100), (1, 86)]));
    lock(&r.engine.result).duties = Duties::from([(0, 50), (1, 0)]);
    r.tick();
    assert_eq!(r.board.last(), Duties::from([(0, 85), (1, 85)]));
    // Readings are missing.
    let mut r = hot();
    r.board.temp(None);
    r.passes(2);
    assert_eq!(fan(&r), 90);
    r.board.temp(Some(40.));
    r.tick();
    assert_eq!(fan(&r), 87);
    // The write fails, and the cooler has to be opened again.
    r.board.on(|op, _| if op == "target" { Err(DeviceError::bad_reply("no")) } else { Ok(()) });
    r.tick();
    r.board.clear();
    r.passes(2);
    assert!((83..87).contains(&fan(&r)), "{}", fan(&r));
    // A nap.
    let mut r = hot();
    let Some(c) = &mut r.cooling else { panic!() };
    c.release();
    c.parked();
    r.clock.advance(20_000);
    r.tick();
    assert_eq!(fan(&r), 69);
    // Two minutes later nothing is left of it.
    r.clock.advance(120_000);
    r.tick();
    assert_eq!(fan(&r), 35);
}

/// It goes on for ever with what it was told last. So it gets rules that are right without anybody, and a speed only for safety.
#[test]
fn a_cooler_that_follows_rules_by_itself_is_told_them_once() {
    let mut r = Rig::new();
    r.board.is_self_driving.store(true, SeqCst);
    r.tick();
    assert_eq!(r.trace.all(), ["connect", "software", "full", "read", "rules"]);
    r.passes(20);
    assert_eq!((r.trace.count("rules"), r.trace.count("target"), r.trace.count("full")), (1, 0, 1));
    assert!(!r.has_alert("duty-conflict") && r.state().cooling == CoolingStatus::Normal);
    // The curve of the fake catalog says 60 at every temperature. What it really runs at is another matter.
    let state = r.state();
    let shown: Vec<_> = state.channels.iter().map(|c| (c.target, c.duty, c.follows.as_deref())).collect();
    assert_eq!(shown, [(Some(70), Some(77), None), (Some(60), Some(33), Some(ids::COOLANT))]);
    // The user changes something, or it cannot do what the profile says.
    *lock(&r.engine.rules) =
        OwnRules { rules: [(0, OwnRule::Fixed(80)), (1, OwnRule::Fixed(40))].into(), reason: "By the coolant.".into() };
    r.passes(3);
    assert_eq!(lock(&r.board.rules).last(), Some(&lock(&r.engine.rules).rules));
    assert_eq!(r.trace.count("rules"), 2);
    assert!(r.state().alerts.iter().any(|a| a.code == "sensor-fallback" && a.message == "By the coolant."));
    // Too hot: everything at full speed at once, whatever its rules say. And after that they are told again.
    r.board.temp(Some(58.));
    r.tick();
    r.full();
    // It takes its time to get there, and nobody loses patience with it.
    r.board.wrong.store(60, SeqCst);
    r.passes(10);
    assert!(!r.has_alert("duty-conflict") && !r.has_alert("cooler-ignored") && r.is_left());
    r.board.wrong.store(0, SeqCst);
    assert_eq!((r.trace.count("rules"), r.trace.count("full")), (2, 2));
    r.board.temp(Some(30.));
    r.tick();
    assert_eq!(r.trace.count("rules"), 3);
    // One reading that is missing changes nothing. After three nobody knows how warm it is.
    r.board.temp(None);
    r.passes(2);
    assert_eq!((r.trace.count("rules"), r.trace.count("full")), (3, 2));
    r.tick();
    r.full();
    r.board.temp(Some(30.));
    r.tick();
    // After a sleep it may have forgotten them.
    r.board.software.store(false, SeqCst);
    r.tick();
    r.trace.tail(&["confirm", "software", "full", "read", "rules"]);
}
/// The coolant is not even warm yet, and the rules would leave the fans slow.
#[test]
fn a_pump_that_stands_still_matters_more_than_rules() {
    let mut r = Rig::new();
    r.board.is_self_driving.store(true, SeqCst);
    r.passes(12);
    let told = lock(&r.board.rules).len();
    assert!(told > 0 && r.board.last() != Duties::from([(0, 100), (1, 100)]));
    r.board.pump(Some(0));
    r.passes(8);
    assert!(r.has_alert("pump-stopped"));
    r.full();
    assert_eq!(lock(&r.board.rules).len(), told);
    r.board.pump(Some(2000));
    r.passes(6);
    assert_eq!(lock(&r.board.rules).len(), told + 1);
}

#[test]
fn rules_that_did_not_get_through_are_told_again() {
    let mut r = Rig::new();
    r.board.is_self_driving.store(true, SeqCst);
    r.board.on(|op, _| if op == "rules" { Err(DeviceError::bad_reply("no")) } else { Ok(()) });
    r.tick();
    assert!(!r.is_left() && r.state().cooling == CoolingStatus::Disconnected);
    r.board.clear();
    r.clock.advance(1000);
    r.tick();
    assert_eq!((r.trace.count("rules"), r.state().cooling), (2, CoolingStatus::Normal));
}

/// Perhaps a part of it is unknown. Each attempt puts it in software mode for a moment, so there are fewer and fewer of them.
#[test]
fn a_cooler_that_cannot_be_used_gets_longer_and_longer_pauses() {
    let mut r = Rig::new();
    let refuses = Arc::new(AtomicBool::new(true));
    let no = refuses.clone();
    r.board.on(move |op, _| if op == "connect" && no.load(SeqCst) { Err(DeviceError::bad_reply("Unknown fan.")) } else { Ok(()) });
    let mut begins = vec![];
    let mut last = 0;
    for second in 0..1500 {
        let before = r.trace.count("connect");
        r.tick();
        if r.trace.count("connect") > before {
            if second - last > 45 {
                begins.push(second - last);
            }
            last = second;
        }
    }
    let rounded: Vec<_> = begins.iter().map(|pause| (pause + 15) / 60).collect();
    assert_eq!(rounded, [1, 2, 4, 8], "{begins:?}");
    let state = r.state();
    assert_eq!(state.devices[0].problem.as_deref(), Some("Unknown fan."));
    assert!(r.has_alert("cooler-ignored"));
    refuses.store(false, SeqCst);
    r.passes(1100);
    assert!(r.state().cooling == CoolingStatus::Normal && r.state().devices[0].problem.is_none() && !r.has_alert("cooler-ignored"));
}

/// There can be several on one controller, and what is wrong with them is not the same.
#[test]
fn an_alarm_names_the_pump_if_there_are_several() {
    let mut r = Rig::new();
    let mut new = Board::new(r.trace.clone());
    if let Some(board) = Arc::get_mut(&mut new) {
        board.channels[1].kind = ChannelKind::Pump;
        board.channels[1].name = "Reservoir".into();
    }
    *lock(&r.plug.0) = Some(new.clone());
    lock(&r.engine.result).duties = [(0, 60), (1, 60)].into();
    let speeds = |first, second| {
        let mut reading = lock(&new.reading);
        (reading.channels[0].rpm, reading.channels[1].rpm) = (first, second);
    };
    let says = |r: &Rig| r.state().alerts.iter().find(|a| a.code.starts_with("pump-")).map(|a| a.message.clone()).unwrap_or_default();
    speeds(Some(2000), Some(0));
    r.passes(16);
    assert!(says(&r).starts_with("Reservoir may have stopped."), "{}", says(&r));
    assert_eq!((r.state().cooling, new.last()), (CoolingStatus::Critical, [(0, 100), (1, 100)].into()), "one that stands still is enough");
    speeds(Some(0), Some(0));
    r.passes(6);
    assert!(says(&r).starts_with("Pump and Reservoir may have stopped."), "{}", says(&r));
    // One that stands still matters more than one that says nothing.
    speeds(None, Some(0));
    r.passes(1);
    assert!(says(&r).starts_with("Reservoir may have stopped."), "{}", says(&r));
    speeds(None, Some(2000));
    r.passes(6);
    assert!(says(&r).starts_with("Pump does not say how fast it runs"), "{}", says(&r));
    speeds(Some(2000), Some(2000));
    r.passes(6);
    assert_eq!(says(&r), "");
}

/// A second cooler that somebody else looks after, and what it says now.
fn neighbour(r: &Rig, id: &str, coolant: Option<f64>) {
    let list = vec![("coolant".into(), "Coolant".into(), SensorKind::Temperature, coolant)];
    r.hub.publish(id, SystemState::default(), Readings { at: r.clock.now(), list });
}

/// From the fourth review: the fans of one controller blew at the radiator of another cooler, and did not care that its liquid boiled.
#[test]
fn a_coolant_that_is_too_hot_anywhere_brings_everything_to_full_speed() {
    let mut r = Rig::new();
    for (minute, coolant, is_full) in [(0, 40., false), (1, 55., true), (2, 50.1, true), (3, 50., false), (4, 54.9, false), (5, 55., true)]
    {
        neighbour(&r, "other", Some(30.));
        neighbour(&r, "hot", Some(coolant));
        r.tick();
        let state = r.state();
        assert_eq!(state.cooling == CoolingStatus::Critical, is_full, "{minute}: {coolant}");
        assert!(!is_full || r.board.last() == Duties::from([(0, 100), (1, 100)]));
        // It says why it is so loud, and does not claim that it is too hot itself.
        assert_eq!((r.has_alert("coolant-elsewhere"), r.has_alert("coolant-critical")), (is_full, false), "{minute}");
    }
    // The other one has dropped out. Its liquid is still hot, but nobody waits for it for ever.
    r.passes(50);
    assert!(r.has_alert("coolant-elsewhere"));
    r.full();
    r.passes(20);
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
    // Too hot itself: that is what counts.
    neighbour(&r, "hot", Some(60.));
    r.board.temp(Some(56.));
    r.tick();
    assert!(r.has_alert("coolant-critical") && !r.has_alert("coolant-elsewhere"));
}

#[test]
fn another_cooler_cannot_clear_the_trip_of_a_missing_one() {
    for has_coolant in [true, false] {
        let mut r = Rig::new();
        r.board.has_coolant.store(has_coolant, SeqCst);
        neighbour(&r, "first", Some(56.));
        neighbour(&r, "second", Some(58.));
        r.tick();
        r.full();
        neighbour(&r, "first", None);
        for _ in 0..10 {
            neighbour(&r, "second", Some(30.));
            r.tick();
            assert!(r.has_alert("coolant-elsewhere"));
            r.full();
        }
        // The first is reporting again, but the hysteresis still applies to its own reading.
        neighbour(&r, "first", Some(50.1));
        r.tick();
        r.full();
        neighbour(&r, "first", Some(50.));
        r.tick();
        assert_eq!(r.state().cooling, CoolingStatus::Normal);
        assert!(!r.has_alert("coolant-elsewhere"));
    }
}

#[test]
fn a_changed_limit_cannot_dismiss_another_coolers_trip() {
    let mut r = Rig::new();
    Arc::make_mut(&mut lock(&r.hub.settings).config).cooling.critical_coolant = 48.;
    neighbour(&r, "hot", Some(49.));
    r.tick();
    r.full();
    Arc::make_mut(&mut lock(&r.hub.settings).config).cooling.critical_coolant = 55.;
    neighbour(&r, "hot", Some(46.));
    r.tick();
    assert!(r.has_alert("coolant-elsewhere"));
    r.full();
    neighbour(&r, "hot", Some(43.));
    r.tick();
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
}

#[test]
fn missing_hot_cooler_gets_a_minute_even_while_another_reports() {
    let mut r = Rig::new();
    neighbour(&r, "hot", Some(56.));
    r.tick();
    neighbour(&r, "hot", None);
    r.clock.advance(58_000);
    neighbour(&r, "other", Some(30.));
    r.tick();
    assert!(r.has_alert("coolant-elsewhere"));
    r.full();
    r.tick();
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
    assert!(!r.has_alert("coolant-elsewhere"));
}

#[test]
fn another_reading_that_expires_during_a_slow_poll_cannot_drive_a_curve() {
    let mut r = Rig::new();
    r.board.has_coolant.store(false, SeqCst);
    neighbour(&r, "other", Some(32.));
    r.clock.advance(2000);
    let clock = r.clock.clone();
    r.board.on(move |op, _| {
        if op == "read" {
            clock.advance(1000);
        }
        Ok(())
    });
    r.tick();
    let seen = lock(&r.engine.seen);
    let sample = seen.last().unwrap();
    assert_eq!(sample.get(ids::COOLANT), None);
    assert_eq!(sample.get("other/coolant"), None);
}

#[test]
fn a_controller_without_coolant_follows_the_hottest_there_is() {
    let mut r = Rig::new();
    r.board.has_coolant.store(false, SeqCst);
    let seen = |r: &Rig| lock(&r.engine.seen).last().and_then(|sample| sample.get(ids::COOLANT));
    r.tick();
    assert_eq!(seen(&r), None);
    for (first, second, hottest) in [
        (Some(30.), Some(41.), Some(41.)),
        (Some(42.), Some(31.), Some(42.)),
        // A lower reading cannot cover for a missing member of the pair.
        (None, Some(33.), None),
        (Some(0.), Some(29.), None),
        (Some(f64::NAN), None, None),
    ] {
        neighbour(&r, "first", first);
        neighbour(&r, "second", second);
        r.tick();
        assert_eq!(seen(&r), hottest);
    }
    // After a minute the remaining sensor can stand in, with a warning.
    r.clock.advance(60_000);
    neighbour(&r, "first", Some(33.));
    r.clock.advance(2000);
    r.tick();
    assert_eq!(seen(&r), Some(33.));
    assert!(r.has_alert("sensor-fallback"));
    r.clock.advance(1000);
    r.tick();
    assert_eq!(seen(&r), None);
}

mod protection;
