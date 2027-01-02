// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use nocue_core::{
    config::{ChannelRule, CoolingConfig, RuleKind, channel_key},
    cooling::{Controlled, CoolingController, OwnRule, ProfileCatalog},
    device::{Abilities, ChannelKind, CoolingChannel},
    sensor::{SensorSnapshot, ids},
    state::CoolingStatus::{Critical, Failsafe, Normal},
};

use super::{
    Any, DEVICE, NOTHING, Readings, Rig, assert_all, channel, chips, controlled, coolant, cooler, curve, drawn, fixed, with, with_fans,
};
use crate::{
    Catalog, Controller,
    controller::{BROKEN, NO_COOLANT},
};

/// From 20% at 30 °C to 100% at 50 °C.
fn steady_curve() -> ChannelRule {
    curve(ids::COOLANT, &[(30.0, 20), (50.0, 100)])
}

// Following the profile

fn rpm(target: u16) -> ChannelRule {
    ChannelRule { kind: RuleKind::Rpm, target_rpm: Some(target), ..Default::default() }
}

#[test]
fn shared_rpm_target_is_regulated_separately_for_different_fans() {
    let mut rig = Rig::new(with(fixed(42), fixed(65), &[(1, rpm(1200)), (2, rpm(1200))]));
    let (mut a, mut b) = (2_000.0, 3_000.0);
    for _ in 0..100 {
        let mut sample = coolant(32.0).and(&ids::fan_rpm(1), a);
        sample.values.insert(ids::fan_rpm(2), b);
        let decision = rig.pass_with(sample);
        assert_eq!(decision.status, Normal);
        assert_eq!((decision.duties[&0], decision.duties[&3]), (65, 42));
        a += 0.5 * (f64::from(decision.duties[&1]) * 20.0 - a);
        b += 0.5 * (f64::from(decision.duties[&2]) * 30.0 - b);
    }
    assert!((a - 1200.0).abs() < 30.0 && (b - 1200.0).abs() < 30.0, "{a}, {b}");
    let hot = rig.pass_with(coolant(57.0).and(&ids::fan_rpm(1), 1700.0));
    assert_eq!(hot.status, Critical);
    assert!(hot.duties.values().all(|d| *d == 100));
}

#[test]
fn rpm_never_controls_a_pump_or_uses_another_fans_reading() {
    let mut rig = Rig::new(with(fixed(48), rpm(600), &[(1, rpm(800)), (2, rpm(100)), (3, rpm(6001))]));
    for _ in 0..50 {
        let mut sample = coolant(32.0).and(ids::PUMP_RPM, 2200.0);
        for fan in 2..=3 {
            sample.values.insert(ids::fan_rpm(fan), 2000.0);
        }
        let d = rig.pass_with(sample);
        for index in 0..4 {
            assert_eq!(d.duties[&index], 100);
        }
        assert_eq!(d.duties[&4], 48);
        assert!(d.reason.contains("RPM"));
    }
}

#[test]
fn rpm_recovers_at_full_speed_and_remembers_a_stall() {
    let mut rig = Rig::new(with(fixed(48), fixed(65), &[(1, rpm(350))]));
    let mut fan = |v| rig.fan_with(coolant(31.0).and(&ids::fan_rpm(1), v));
    let mut last = 100;
    for _ in 0..100 {
        let next = fan(1400.0);
        assert!(next + 1 >= last);
        last = next;
    }
    assert_eq!(fan(1400.0), 20);
    assert_eq!(fan(0.0), 100);
    for _ in 0..100 {
        assert!(fan(1400.0) >= 30);
    }
    assert_eq!(fan(1400.0), 30);
    for bad in [f64::INFINITY, -100.0, f64::NAN, 65535.0] {
        assert_eq!(fan(bad), 100);
        assert!(fan(1400.0) >= 99);
    }
}

#[test]
fn an_unused_hydro_output_cannot_trip_an_rpm_target_that_the_cooler_replaces() {
    let channels = [channel(0, ChannelKind::Pump), channel(1, ChannelKind::Fan), channel(2, ChannelKind::Fan)];
    let hydro = Controlled { self_driving: true, ..controlled(&channels) };
    let abilities = Abilities { most_points: 7, steps: Default::default() };
    let balanced = OwnRule::Curve(Catalog.built_in()[1].fans.points.clone());
    for target in [1200, 3000] {
        let config = with_fans(rpm(target));
        let mut controller = Controller::new();
        for second in 0..60 {
            let mut sample = coolant(35.0).snapshot(Duration::from_secs(second));
            sample.values.insert(ids::fan_rpm(1), if second % 2 == 0 { 700.0 } else { 2400.0 });
            sample.values.insert(ids::fan_rpm(2), 0.0);
            let decision = controller.decide(&config, hydro, &sample);
            assert_eq!((decision.status, decision.reason.as_str()), (Normal, ""));
            assert_eq!(decision.duties, [(0, 100), (1, 42), (2, 42)].into());
            assert_eq!(decision.follows, [(1, ids::COOLANT.into()), (2, ids::COOLANT.into())].into());
            let own = controller.rules(&config, hydro, &sample, &abilities);
            assert_eq!(own.rules[&1], balanced);
            assert_eq!(own.rules[&2], balanced);
            assert!(own.reason.contains("an RPM target"));
        }
        let hot = coolant(52.0).snapshot(Duration::from_secs(60));
        assert_eq!(controller.decide(&config, hydro, &hot).status, Critical);
        // With software feedback the same missing speed still matters.
        let sample = coolant(35.0).and(&ids::fan_rpm(1), 700.0);
        assert_eq!(Controller::new().decide(&config, controlled(&channels), &sample).status, Failsafe);
    }
}

#[test]
fn rpm_resumes_at_the_held_duty_after_one_or_two_missing_coolant_readings() {
    let mut rig = Rig::new(with(fixed(40), fixed(70), &[(1, rpm(1200))]));
    let tach = ids::fan_rpm(1);
    let sample = || coolant(35.0).and(&tach, 2000.0);
    for _ in 0..40 {
        rig.pass_with(sample());
    }
    for gaps in [1, 2] {
        let before = rig.pass_with(sample());
        assert_eq!(before.duties[&1], 61 - gaps);
        for _ in 0..gaps {
            assert_eq!(rig.pass_with(NOTHING.and(&tach, 2000.0)), before);
        }
        assert_eq!(rig.pass_with(sample()), before);
    }
    // A genuinely late pass and a failed tachometer still demand a restart at full speed.
    rig.now += Duration::from_secs(6);
    assert_eq!(rig.fan_with(sample()), 100);
    assert_eq!(rig.fan_with(sample()), 99);
    assert_eq!(rig.fan_with(NOTHING.and(&tach, 2000.0)), 99);
    let lost = rig.pass(coolant(35.0));
    assert_eq!(lost.duties[&1], 100);
    assert!(lost.reason.contains("RPM"));
}

#[test]
fn combined_source_tracks_cpu_and_all_gpu_cores_and_drops_stale_values() {
    use nocue_core::sensor::{SensorInfo, SensorKind, add_chip_max};
    let mut info = [ids::CPU_TEMPERATURE, ids::GPU_TEMPERATURE, "gpu.2.temperature", ids::GPU_HOTSPOT, "gpu.2.memory.temperature"]
        .into_iter()
        .map(|id| SensorInfo::new(id, id, SensorKind::Temperature))
        .collect::<Vec<_>>();
    let mut values = chips(43.0, 60.0).values();
    values.insert("gpu.2.temperature".into(), 78.0);
    values.insert("gpu.2.memory.temperature".into(), 92.0);
    values.insert(ids::GPU_HOTSPOT.into(), 89.0);
    add_chip_max(&mut info, &mut values);
    assert_eq!(values[ids::CPU_GPU_TEMPERATURE], 78.0);
    values.insert(ids::CPU_TEMPERATURE.into(), 81.0);
    add_chip_max(&mut info, &mut values);
    assert_eq!(values[ids::CPU_GPU_TEMPERATURE], 81.0);
    values.remove("gpu.2.temperature");
    add_chip_max(&mut info, &mut values);
    assert!(!values.contains_key(ids::CPU_GPU_TEMPERATURE));
    assert_eq!(info.iter().filter(|s| s.id == ids::CPU_GPU_TEMPERATURE).count(), 1);
}

#[test]
fn the_first_pass_goes_straight_to_the_profile() {
    for profile in Catalog.built_in() {
        for step in 0..20 {
            let temperature = 20.0 + 1.6 * f64::from(step);
            let decision = Rig::profile(&profile.id).pass(coolant(temperature));
            assert_eq!((decision.status, decision.reason.as_str()), (Normal, ""));
            for (channel, duty) in decision.duties {
                let rule = if channel == 0 { &profile.pump } else { &profile.fans };
                let expected = if rule.kind == RuleKind::Fixed { 100 } else { Catalog.evaluate(&rule.points, temperature) };
                assert_eq!(duty, expected, "{} at {temperature}", profile.id);
            }
        }
    }
}

#[test]
fn an_override_changes_only_its_own_fan_and_never_the_pump() {
    let own = [(3, curve(ids::CPU_TEMPERATURE, &[(40.0, 20), (80.0, 60)])), (0, fixed(0))];
    let mut rig = Rig::new(with(fixed(45), fixed(70), &own));
    let duties = rig.pass(coolant(30.0).cpu(60.0)).duties;
    assert_eq!(duties, [(0, 70), (1, 45), (2, 45), (3, 40), (4, 45), (5, 45), (6, 45)].into());
    let duties = rig.passes(60, coolant(30.0).cpu(90.0)).duties;
    assert_eq!((duties[&3], duties[&0], duties[&1]), (60, 70, 45));
}

#[test]
fn speeds_rise_quickly_and_fall_slowly_and_end_on_the_curve() {
    let mut rig = Rig::profile("balanced");
    assert_eq!(rig.passes(5, coolant(30.0)).duties[&1], 30);

    let mut up = vec![30];
    while up.last() < Some(&100) {
        up.push(rig.fan(coolant(48.0)));
    }
    assert!((4..=11).contains(&up.len()) && up.is_sorted(), "{up:?}");

    let mut down = vec![100];
    while down.last() > Some(&30) && down.len() < 200 {
        down.push(rig.fan(coolant(30.0)));
    }
    assert!((45..=120).contains(&down.len()), "{down:?}");
    assert!(down.windows(2).all(|step| (0..=1).contains(&(i16::from(step[0]) - i16::from(step[1])))), "{down:?}");
    assert_eq!(rig.passes(30, coolant(30.0)).duties[&1], 30);
}

#[test]
fn a_wobbling_coolant_reading_does_not_make_the_fans_wobble() {
    let mut any = Any(1);
    // Far steeper than the built-in curves: 16 points of speed per degree.
    let mut rig = Rig::new(with_fans(curve(ids::COOLANT, &[(35.0, 20), (40.0, 100)])));
    rig.passes(5, coolant(37.2));
    let speeds: Vec<_> = (0..1800).map(|_| rig.fan(coolant((any.between(36.8, 37.2) * 10.0).round() / 10.0))).collect();
    let (low, high) = (speeds.iter().min().unwrap(), speeds.iter().max().unwrap());
    assert!(high - low <= 2, "{low} to {high}");
    assert!(speeds.windows(2).filter(|pair| pair[0] != pair[1]).count() <= 45);
}

#[test]
fn a_small_drop_counts_once_it_has_lasted_for_half_a_minute() {
    let mut rig = Rig::new(with_fans(curve(ids::COOLANT, &[(35.0, 20), (40.0, 100)])));
    assert_eq!(rig.fan(coolant(37.2)), 55);
    let speeds: Vec<_> = (0..36).map(|_| rig.fan(coolant(36.9))).collect();
    assert!(speeds[..29].iter().all(|speed| *speed == 55), "{speeds:?}");
    assert_eq!(speeds[29..], [54, 53, 52, 51, 50, 50, 50]);
    // A larger one counts at once.
    assert_eq!([rig.fan(coolant(36.3)), rig.fan(coolant(36.3))], [49, 48]);
}

#[test]
fn short_bursts_on_the_cpu_are_mostly_smoothed_away_but_a_real_load_is_followed() {
    let mut rig = Rig::new(with_fans(curve(ids::CPU_TEMPERATURE, &[(40.0, 30), (90.0, 100)])));
    let idle = rig.passes(11, coolant(30.0).cpu(45.0)).duties[&1];
    // One second at 80 °C in every eight, which is what a desktop does when windows open. The bare curve would swing by 49 points.
    let speeds: Vec<_> = (0..240).map(|i| rig.fan(coolant(30.0).cpu(if i % 8 == 0 { 80.0 } else { 45.0 }))).skip(60).collect();
    let (low, high) = (speeds.iter().min().unwrap(), speeds.iter().max().unwrap());
    assert!(high - low <= 2 && high - idle <= 25, "{low} to {high}, idle {idle}");
    assert!(rig.passes(12, coolant(30.0).cpu(85.0)).duties[&1] >= 80);
    // The curve says 37 for 45 °C, and that is where it ends.
    assert_eq!(rig.passes(240, coolant(30.0).cpu(45.0)).duties[&1], 37);
}

/// What the C# version, which was reviewed and measured, makes of a load, its end, short bursts and a reading that wobbles. It guards the
/// numbers in the controller, which the other tests leave some room.
#[test]
fn speeds_are_those_of_the_reviewed_version() {
    const PUMP: [u8; 140] = [
        64, 64, 64, 64, 64, 65, 66, 66, 67, 68, 69, 70, 70, 71, 72, 73, 74, 74, 75, 76, 77, 78, 78, 79, 80, 81, 82, 82, 83, 84, 84, 84, 83,
        83, 83, 82, 82, 82, 81, 80, 80, 79, 79, 79, 78, 78, 78, 77, 77, 77, 76, 76, 76, 75, 74, 74, 73, 73, 73, 72, 72, 72, 71, 71, 71, 70,
        70, 70, 69, 68, 68, 67, 67, 67, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66,
        66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66, 66,
        66, 66, 66, 66, 66, 66, 66, 66,
    ];
    const FAN: [u8; 140] = [
        37, 37, 37, 37, 37, 46, 53, 59, 64, 69, 72, 76, 78, 81, 82, 84, 85, 87, 88, 88, 89, 90, 90, 91, 91, 91, 92, 92, 92, 92, 92, 92, 92,
        91, 90, 89, 88, 87, 86, 85, 84, 83, 82, 81, 80, 79, 78, 77, 76, 75, 74, 73, 72, 71, 70, 69, 68, 67, 66, 65, 64, 63, 62, 61, 60, 59,
        58, 57, 56, 55, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54,
        54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 54, 53, 52, 51, 50, 49, 48, 47, 47, 47, 47, 47, 47, 47, 47, 47, 47, 47, 47, 47, 47, 47, 47,
        47, 47, 47, 47, 47, 47, 47, 47,
    ];
    let tenths = |temperature: f64| (temperature * 10.0).round() / 10.0;
    let readings = |second: u8| match second {
        0..5 => (32.0, 45.0),
        5..30 => (tenths(32.0 + 0.4 * f64::from(second - 4)), 85.0),
        30..75 => (tenths(42.0 - 0.2 * f64::from(second - 29)), 50.0),
        75..100 => (33.0, if second.is_multiple_of(4) { 62.0 } else { 48.0 }),
        _ => (if second.is_multiple_of(3) { 32.8 } else { 33.2 }, 48.0),
    };
    let fans = curve(ids::CPU_TEMPERATURE, &[(40.0, 30), (90.0, 100)]);
    let mut rig = Rig::new(with(fans, curve(ids::COOLANT, &[(30.0, 60), (50.0, 100)]), &[]));
    let duties: Vec<_> = (0..140)
        .map(|second| {
            let (liquid, chip) = readings(second);
            let duties = rig.pass(coolant(liquid).cpu(chip)).duties;
            (duties[&0], duties[&1])
        })
        .collect();
    assert_eq!(duties, PUMP.into_iter().zip(FAN).collect::<Vec<_>>());
}

#[test]
fn picking_another_profile_is_heard_at_once_but_saving_the_same_one_again_changes_nothing() {
    let mut rig = Rig::profile("max");
    assert_eq!(rig.fan(coolant(40.0)), 100);
    rig.config = Rig::profile("quiet").config;
    assert_eq!(rig.fan(coolant(40.0)), 46);

    rig.config = with_fans(steady_curve());
    assert_eq!(rig.fan(coolant(50.0)), 100);
    assert_eq!(rig.fan(coolant(30.0)), 99);
    // Another profile was edited, or this one renamed: the curve is the same.
    rig.config = with_fans(steady_curve());
    rig.config.profiles[0].name = "Other name".into();
    assert_eq!(rig.fan(coolant(30.0)), 98);
}

#[test]
fn a_late_pass_counts_for_a_few_seconds_at_most() {
    let mut rig = Rig::profile("balanced");
    assert_eq!(rig.fan(coolant(49.0)), 100);
    rig.now += Duration::from_secs(2);
    assert_eq!(rig.fan(coolant(30.0)), 97);
    rig.now += Duration::from_secs(400 * 86_400);
    assert_eq!(rig.fan(coolant(30.0)), 92);
    // Two passes with the same time, or a time from before: the fans still follow, at the usual pace.
    for back in [1, 5] {
        rig.now -= Duration::from_secs(back);
        let before = rig.controller.decide(&rig.config, controlled(&cooler()), &coolant(30.0).snapshot(rig.now)).duties[&1];
        assert_eq!(rig.controller.decide(&rig.config, controlled(&cooler()), &coolant(30.0).snapshot(rig.now)).duties[&1], before - 1);
    }
}

#[test]
fn reset_forgets_speeds_and_failures() {
    let mut rig = Rig::profile("balanced");
    rig.pass(coolant(56.0));
    rig.controller.reset();
    assert_eq!(rig.pass(coolant(51.0)).status, Normal);
    rig.pass(NOTHING);
    rig.pass(NOTHING);
    rig.controller.reset();
    rig.pass(coolant(30.0));
    assert_eq!(rig.fan(NOTHING), 30);

    // The cooler may have been doing anything since then, so there is nothing to hold.
    let mut rig = Rig::new(with(fixed(40), fixed(60), &[]));
    rig.pass(coolant(30.0));
    rig.controller.reset();
    assert_all(100, &rig.pass(NOTHING));
}

/// From the review: after ten minutes on Max with the processor at 90 °C, a curve went on with the 30 °C from before. The fans stood still
/// for ten seconds and took 43 to reach full speed.
#[test]
fn a_curve_that_takes_over_starts_with_the_temperature_of_now() {
    let steep = with_fans(curve(ids::CPU_TEMPERATURE, &[(80.0, 0), (90.0, 100)]));
    let mut rig = Rig::new(steep.clone());
    assert_eq!(rig.fan(coolant(30.0).cpu(30.0)), 0);
    rig.config = Rig::profile("max").config;
    rig.passes(600, coolant(35.0).cpu(90.0));
    rig.config = steep;
    assert_eq!(rig.fan(coolant(35.0).cpu(90.0)), 100);

    // One curve after another for the same sensor.
    rig.config = with_fans(curve(ids::CPU_TEMPERATURE, &[(40.0, 20), (90.0, 90)]));
    rig.passes(300, coolant(35.0).cpu(40.0));
    rig.config = with_fans(curve(ids::CPU_TEMPERATURE, &[(40.0, 20), (90.0, 95)]));
    assert_eq!(rig.fan(coolant(35.0).cpu(90.0)), 95);
}

/// Three ways to lose sight of a sensor for a minute. It was cool before and is hot after it, so the fans have no reason to slow down in
/// between, or to take their time.
#[test]
fn after_a_gap_the_average_starts_again() {
    const MEMORY: &str = "memory.temperature";
    let at = |memory: Option<f64>, temperature| {
        let mut snapshot = coolant(temperature).snapshot(Duration::ZERO);
        snapshot.values.extend(memory.map(|t| (MEMORY.to_owned(), t)));
        snapshot
    };
    let start = || {
        let mut rig = Rig::new(with_fans(curve(MEMORY, &[(40.0, 20), (90.0, 100)])));
        (0..60).for_each(|_| assert_eq!(rig.fan_with(at(Some(40.0), 35.0)), 20));
        rig
    };

    // Too hot: nobody follows the curve in that time.
    let mut rig = start();
    (0..60).for_each(|_| assert_eq!(rig.fan_with(at(Some(90.0), 52.0)), 100));
    (0..60).for_each(|_| assert_eq!(rig.fan_with(at(Some(90.0), 40.0)), 100));

    // No reading. The coolant steps in, and at 35 °C the Balanced curve says 42%.
    let mut rig = start();
    let speeds: Vec<_> = (0..60).map(|_| rig.fan_with(at(None, 35.0))).collect();
    assert_eq!((&speeds[..5], speeds[59]), (&[20, 20, 30, 40, 42][..], 42));
    assert_eq!([(); 7].map(|()| rig.fan_with(at(Some(90.0), 35.0))), [52, 62, 72, 82, 92, 100, 100]);

    // No passes. The late one counts for five seconds, and at ten points a second the fans are at full speed three passes later.
    let mut rig = start();
    rig.now += Duration::from_secs(60);
    assert_eq!([(); 4].map(|()| rig.fan_with(at(Some(90.0), 35.0))), [70, 80, 90, 100]);
}

/// Two missed readings are held, not forgotten: a processor that is busy for a moment right after them still counts for little.
#[test]
fn a_short_gap_keeps_the_average() {
    let mut rig = Rig::new(with_fans(curve(ids::CPU_TEMPERATURE, &[(40.0, 20), (90.0, 100)])));
    rig.passes(60, coolant(30.0).cpu(40.0));
    rig.passes(2, NOTHING);
    assert!(rig.fan(coolant(30.0).cpu(90.0)) <= 35);
}

// Rule 1: the pump

#[test]
fn the_pump_never_gets_less_than_50_percent() {
    let slow = [fixed(0), fixed(49), curve(ids::COOLANT, &[(20.0, 0), (60.0, 10)]), curve(ids::CPU_TEMPERATURE, &[(90.0, 5)])];
    for rule in slow {
        let mut rig = Rig::new(with(fixed(0), rule, &[]));
        for _ in 0..20 {
            let duties = rig.pass(coolant(30.0).cpu(40.0)).duties;
            assert_eq!((duties[&0], duties[&1]), (50, 0));
        }
    }
    // Two entries for one channel, one of them a pump: the pump's limit holds whichever comes first.
    let (pump, fan) = (cooler()[0].clone(), channel(0, ChannelKind::Fan));
    for channels in [[pump.clone(), fan.clone()], [fan, pump]] {
        let decision =
            Controller::new().decide(&with(fixed(0), fixed(0), &[]), controlled(&channels), &coolant(30.0).snapshot(Duration::ZERO));
        assert_eq!(decision.duties, [(0, 50)].into());
    }
}

// Rule 2: no readings, or an error

/// The processor gets hot at the same moment. That changes nothing: rule 2 says that the last good speeds are written again, so the fan
/// that follows it waits as well.
#[test]
fn without_a_coolant_reading_speeds_are_held_for_two_passes_and_then_everything_runs_at_full_speed() {
    let own = [(2, curve(ids::CPU_TEMPERATURE, &[(30.0, 10), (90.0, 100)])), (5, fixed(35))];
    let mut rig = Rig::new(with(steady_curve(), fixed(60), &own));
    let good = rig.pass(coolant(40.0).cpu(30.0));
    assert_eq!((good.duties[&1], good.duties[&2]), (60, 10));
    for _ in 0..2 {
        assert_eq!(rig.pass(NOTHING.cpu(90.0)), good);
    }
    for _ in 0..5 {
        let lost = rig.pass(NOTHING.cpu(90.0));
        assert_eq!((lost.status, lost.reason.as_str()), (Failsafe, NO_COOLANT));
        assert_all(100, &lost);
    }
    let back = rig.pass(coolant(40.0).cpu(30.0));
    assert_eq!((back.status, back.reason.as_str(), back.duties[&1]), (Normal, "", 99));
}

#[test]
fn after_a_bad_start_the_fans_come_down_gently_too() {
    for bad in [NOTHING, coolant(58.0)] {
        let mut rig = Rig::profile("balanced");
        assert_all(100, &rig.pass(bad));
        assert_eq!([rig.fan(coolant(30.0)), rig.fan(coolant(30.0))], [99, 98]);
    }
}

#[test]
fn two_missing_readings_now_and_then_never_count_up_to_three() {
    let mut rig = Rig::profile("balanced");
    for _ in 0..30 {
        assert_eq!(rig.pass(coolant(35.0)).status, Normal);
        assert_eq!([rig.fan(NOTHING), rig.fan(NOTHING)], [42, 42]);
    }
}

#[test]
fn with_nothing_to_hold_the_answer_is_full_speed() {
    for config in [Rig::profile("balanced").config, with(fixed(40), fixed(60), &[])] {
        let mut rig = Rig::new(config);
        for _ in 0..4 {
            let decision = rig.pass(NOTHING);
            assert_eq!((decision.status, decision.reason.as_str()), (Failsafe, NO_COOLANT));
            assert_all(100, &decision);
        }
    }
}

/// The reason belongs to the speeds that are held. Without it the warning would go and come back.
#[test]
fn what_is_held_keeps_its_reason() {
    let mut rig = Rig::new(with_fans(curve(ids::CPU_TEMPERATURE, &[(30.0, 20), (90.0, 80)])));
    let good = rig.pass(coolant(40.0));
    assert!(good.reason.starts_with("The CPU temperature cannot be read"));
    assert_eq!([rig.pass(NOTHING), rig.pass(NOTHING)], [good.clone(), good]);
}

/// A fan whose own sensor is missing as well is not held for two passes more when the coolant comes back. That stands in for it at once.
#[test]
fn passes_held_without_the_coolant_count_for_every_other_sensor_too() {
    let mut rig = Rig::new(with(fixed(40), fixed(60), &[(6, curve(ids::COOLER_PROBE, &[(20.0, 20), (40.0, 60)]))]));
    rig.pass(coolant(30.0).probe(30.0));
    assert_eq!([NOTHING, NOTHING, coolant(30.0)].map(|readings| rig.pass(readings).duties[&6]), [40, 40, 39]);
}

#[test]
fn a_coolant_reading_that_cannot_be_true_is_no_reading() {
    for nonsense in [f64::NAN, f64::NEG_INFINITY, 0.0, -0.0, -55.0] {
        let mut rig = Rig::profile("balanced");
        rig.pass(coolant(35.0));
        assert_eq!([rig.fan(coolant(nonsense)), rig.fan(coolant(nonsense))], [42, 42], "{nonsense}");
        assert_eq!(rig.pass(coolant(nonsense)).status, Failsafe, "{nonsense}");
    }
}

/// A broken sensor often says 0, and a curve would take that for a cold chip. A load of 0 is a quiet PC.
#[test]
fn no_part_of_a_running_pc_is_as_cold_as_0_degrees() {
    let decide =
        |sensor: &str, value| Rig::new(with_fans(curve(sensor, &[(0.0, 0), (80.0, 80)]))).pass_with(coolant(35.0).and(sensor, value));
    for sensor in [
        ids::CPU_TEMPERATURE,
        ids::GPU_TEMPERATURE,
        ids::GPU_HOTSPOT,
        "gpu.2.hotspot",
        ids::GPU_MEMORY_TEMPERATURE,
        "memory.1.temperature",
        ids::COOLER_PROBE,
        "cooler.probe1",
        "cooler.probe2",
        "cooler.probe3",
        "cooler.probe4",
        "hub:ONE/probe2",
        "cooler.link-1-temperature",
        "hub:ONE/link-1-temperature",
    ] {
        for value in [0.0, -35.0] {
            let decision = decide(sensor, value);
            assert_eq!((decision.duties[&1], decision.follows[&1].as_str()), (42, ids::COOLANT), "{sensor} at {value}");
            assert!(!decision.reason.is_empty(), "{sensor} at {value}");
        }
    }
    assert_eq!([ids::CPU_LOAD, ids::GPU_POWER].map(|id| decide(id, 0.0).duties[&1]), [0, 0]);
}

#[test]
fn numbered_probes_respond_without_chip_averaging_with_or_without_a_device_name() {
    for sensor in ["cooler.probe2", "hub:ONE/probe2"] {
        let mut rig = Rig::new(with_fans(curve(sensor, &[(20.0, 20), (40.0, 40)])));
        let mut fan = |value| rig.fan_with(coolant(35.0).and(sensor, value));
        assert_eq!([fan(30.0), fan(38.0), fan(37.0)], [30, 38, 37], "{sensor}");
    }
}

#[test]
fn a_panic_becomes_full_speed_and_does_not_outlive_its_pass() {
    let mut rig = Rig::profile("balanced");
    assert_eq!(rig.fan(coolant(30.0)), 30);
    rig.controller.break_down = true;
    for _ in 0..3 {
        let decision = rig.pass(coolant(30.0));
        assert_eq!((decision.status, decision.reason.as_str()), (Failsafe, BROKEN));
        assert_all(100, &decision);
    }
    rig.controller.break_down = false;
    let decision = rig.pass(coolant(30.0));
    assert_eq!((decision.status, decision.reason.as_str(), decision.duties[&1]), (Normal, "", 99));

    // What was good before it is not brought back when the coolant reading goes missing right after it.
    rig.controller.break_down = true;
    rig.pass(coolant(30.0));
    rig.controller.break_down = false;
    assert_all(100, &rig.pass(NOTHING));
}

#[test]
fn a_panic_does_not_end_a_critical_phase() {
    let mut rig = Rig::profile("balanced");
    rig.pass(coolant(56.0));
    rig.controller.break_down = true;
    rig.pass(coolant(54.0));
    rig.controller.break_down = false;
    assert_eq!(rig.pass(coolant(51.0)).status, Critical);
}

#[test]
fn without_channels_there_is_nothing_to_decide() {
    for readings in [NOTHING, coolant(30.0), coolant(60.0)] {
        let snapshot = readings.snapshot(Duration::ZERO);
        assert!(Controller::new().decide(&CoolingConfig::default(), controlled(&[]), &snapshot).duties.is_empty());
    }
}

#[test]
fn a_damaged_curve_never_runs_slower_than_it_was_drawn() {
    // Drawn from 40% at 30 °C through 20% and 60% to 100% at the point that lost its temperature. That one counts from 45 °C now.
    let mut rig = Rig::new(with_fans(curve(ids::COOLANT, &[(30.0, 40), (40.0, 20), (45.0, 60), (f64::NAN, 100)])));
    assert_eq!([30.0, 40.0, 42.5, 45.0].map(|temperature| rig.passes(60, coolant(temperature)).duties[&1]), [40, 40, 70, 100]);
    rig.config = with_fans(curve(ids::COOLANT, &[]));
    assert_eq!(rig.fan(coolant(30.0)), 100);
}

// Sensors that are missing. What steps in is the coolant if there is any, then the hotter chip, and then full speed.

#[test]
fn without_its_sensor_a_curve_gives_way_to_the_balanced_one_on_coolant_and_the_reason_says_so() {
    for (sensor, name) in [
        (ids::CPU_TEMPERATURE, "The CPU temperature"),
        (ids::CPU_LOAD, "The CPU load"),
        (ids::GPU_TEMPERATURE, "The GPU temperature"),
        (ids::GPU_LOAD, "The GPU load"),
        (ids::GPU_POWER, "The GPU power"),
        (ids::MEMORY_LOAD, "The memory load"),
        (ids::COOLER_PROBE, "The probe"),
        ("hub:ONE/probe2", "The probe"),
        ("somewhere", "A sensor of a cooling curve"),
    ] {
        let own = [(1, curve(sensor, &[(30.0, 0), (90.0, 10)]))];
        let mut rig = Rig::new(with(fixed(40), curve(sensor, &[(30.0, 50), (90.0, 60)]), &own));
        for _ in 0..12 {
            let decision = rig.pass(coolant(45.0));
            assert_eq!(decision.status, Normal);
            assert_eq!(decision.reason, format!("{name} cannot be read, so the coolant is used instead, with the Balanced curve."));
            assert_eq!((decision.duties[&0], decision.duties[&1], decision.duties[&2]), (94, 90, 40));
            assert_eq!(decision.follows, [(0, ids::COOLANT.into()), (1, ids::COOLANT.into())].into());
        }
    }
}

/// From the review: with a curve at 100% from end to end, the fans went down to 30% when the processor's sensor failed, and back up to 100%
/// in one step whenever it said something for once.
#[test]
fn without_a_chip_sensor_the_speed_is_at_least_the_lowest_of_the_curve() {
    let full = curve(ids::CPU_TEMPERATURE, &[(40.0, 100), (90.0, 100)]);
    let own = [(1, curve(ids::GPU_TEMPERATURE, &[(40.0, 55), (90.0, 100)]))];
    let mut rig = Rig::new(with(full.clone(), full, &own));
    assert_eq!(rig.pass(coolant(30.0).cpu(90.0)).duties, [(0, 100), (1, 55), (2, 100), (3, 100), (4, 100), (5, 100), (6, 100)].into());
    for pass in 0..120 {
        let decision = rig.pass(coolant(30.0));
        assert_eq!((decision.duties[&0], decision.duties[&1], decision.duties[&2]), (100, 55, 100));
        // The processor's reading is waited for at first, the other one was never there.
        let lost = if pass < 2 { "The GPU temperature cannot" } else { "The CPU temperature and the GPU temperature cannot" };
        assert!(decision.status == Normal && decision.reason.starts_with(lost), "{pass}: {}", decision.reason);
    }
    // Where the Balanced curve asks for more, it counts.
    assert_eq!(rig.passes(5, coolant(45.0)).duties[&1], 90);
}

#[test]
fn several_sensors_can_be_missing_at_once() {
    let own = [
        (1, curve(ids::CPU_TEMPERATURE, &[(30.0, 0), (90.0, 10)])),
        (2, curve(ids::GPU_LOAD, &[(30.0, 0), (90.0, 10)])),
        (3, curve("somewhere", &[(30.0, 0), (90.0, 10)])),
    ];
    let mut rig = Rig::new(with(fixed(40), fixed(60), &own));
    let decision = rig.passes(3, coolant(40.0));
    assert_eq!((decision.status, decision.duties[&1], decision.duties[&2], decision.duties[&3]), (Normal, 65, 65, 65));
    assert_eq!(
        decision.reason,
        "A sensor of a cooling curve, the CPU temperature and the GPU load cannot be read, so the coolant is used instead, with the \
         Balanced curve."
    );
}

/// One or two passes without a reading are nothing that anybody has to hear or read about.
#[test]
fn a_missing_reading_is_waited_for_and_the_change_after_that_is_smooth() {
    let mut rig = Rig::new(with_fans(curve(ids::CPU_TEMPERATURE, &[(30.0, 20), (90.0, 80)])));
    let with_cpu = coolant(30.0).cpu(60.0);
    let good = rig.pass(with_cpu);
    assert_eq!((good.duties[&1], good.reason.as_str()), (50, ""));
    for _ in 0..10 {
        assert_eq!([coolant(30.0), coolant(30.0), with_cpu].map(|readings| rig.pass(readings)), [(); 3].map(|()| good.clone()));
    }
    // Down to the 30% of the Balanced curve, back again, and up with warm coolant.
    let steps = [coolant(30.0), coolant(30.0), coolant(30.0), coolant(30.0), with_cpu, with_cpu, with_cpu];
    assert_eq!(steps.map(|readings| rig.fan(readings)), [50, 50, 49, 48, 50, 50, 50]);
    assert_eq!([(); 6].map(|()| rig.fan(coolant(46.0))), [50, 50, 60, 70, 80, 90]);
}

/// The user has just picked it and wants to hear it.
#[test]
fn a_new_curve_does_not_wait_for_a_sensor_that_is_not_there() {
    let mut rig = Rig::new(with_fans(fixed(80)));
    assert_eq!(rig.fan(coolant(30.0)), 80);
    rig.config = with_fans(curve(ids::CPU_TEMPERATURE, &[(30.0, 20), (90.0, 80)]));
    let decision = rig.pass(coolant(30.0));
    assert_eq!((decision.duties[&1], decision.reason.is_empty()), (30, false));
}

/// A fan that was unplugged for a while. Nobody knows what it did in the meantime, so its old speed means nothing.
#[test]
fn a_channel_that_was_gone_starts_anew() {
    let config = with_fans(curve(ids::CPU_TEMPERATURE, &[(30.0, 20), (90.0, 80)]));
    let (all, mut controller) = (cooler(), Controller::new());
    let mut decide = |channels: &[CoolingChannel], readings: Readings, second: u64| {
        controller.decide(&config, controlled(channels), &readings.snapshot(Duration::from_secs(second)))
    };
    assert_eq!(decide(&all, coolant(30.0).cpu(60.0), 1).duties[&1], 50);
    assert_eq!(decide(&all[..1], coolant(30.0).cpu(60.0), 2).duties.len(), 1);
    let decision = decide(&all, coolant(45.0), 3);
    assert_eq!((decision.duties[&1], decision.follows[&1].as_str()), (90, ids::COOLANT));
}

#[test]
fn without_cpu_and_coolant_the_speed_is_held_and_then_full() {
    let mut rig = Rig::new(with(curve(ids::CPU_TEMPERATURE, &[(30.0, 20), (90.0, 80)]), fixed(60), &[]));
    rig.pass(coolant(30.0).cpu(60.0));
    for _ in 0..2 {
        // Held, not replaced: the reason must not speak of a coolant that is missing as well.
        let held = rig.pass(NOTHING);
        assert_eq!((held.duties[&1], held.reason.as_str(), held.follows[&1].as_str()), (50, "", ids::CPU_TEMPERATURE));
    }
    let lost = rig.pass(NOTHING);
    assert_all(100, &lost);
    assert!(lost.follows.is_empty());
}

#[test]
fn a_probe_that_goes_missing_changes_only_its_own_fans() {
    let own = [(6, curve(ids::COOLER_PROBE, &[(20.0, 20), (40.0, 60)]))];
    let mut rig = Rig::new(with(fixed(40), fixed(60), &own));
    assert_eq!(rig.pass(coolant(30.0).probe(30.0)).duties[&6], 40);
    for _ in 0..2 {
        let held = rig.pass(coolant(30.0));
        assert_eq!((held.duties[&6], held.reason.as_str()), (40, ""));
    }
    let lost = rig.pass(coolant(30.0));
    assert_eq!((lost.status, lost.follows), (Normal, [(6, ids::COOLANT.into())].into()));
    assert_eq!(lost.reason, "The probe cannot be read, so the coolant is used instead, with the Balanced curve.");
    assert_eq!(lost.duties, [(0, 60), (1, 40), (2, 40), (3, 40), (4, 40), (5, 40), (6, 39)].into());
    assert_eq!(rig.pass(coolant(30.0).probe(30.0)).duties[&6], 40);
}

/// Every sensor of a cooler can also be had by the id of its device.
#[test]
fn the_coolant_of_a_certain_cooler_gives_way_to_another_one_with_the_same_curve() {
    let own = curve("cooler:OTHER/coolant", &[(30.0, 45), (50.0, 85)]);
    let mut rig = Rig::new(with_fans(own));
    let decision = rig.pass_with(coolant(30.0).and("cooler:OTHER/coolant", 40.0));
    assert_eq!((decision.duties[&1], decision.follows[&1].as_str()), (65, "cooler:OTHER/coolant"));
    // Like all liquid it needs no average, and zero degrees is a failure there too.
    assert_eq!(rig.pass_with(coolant(30.0).and("cooler:OTHER/coolant", 44.0)).duties[&1], 73);
    let last = (0..30).map(|_| rig.pass_with(coolant(30.0).and("cooler:OTHER/coolant", 0.0))).last().unwrap();
    assert_eq!((last.duties[&1], last.follows[&1].as_str()), (45, ids::COOLANT));
    assert_eq!(last.reason, "The coolant temperature of a curve cannot be read, so that of another cooler is used instead.");
}

// Controllers that only turn case fans

/// The built-in curves are made for coolant. A chip is read as if it were some, so that all four profiles still differ, and each is as fast
/// as one would want it for air.
#[test]
fn without_any_coolant_the_built_in_profiles_follow_the_hotter_chip() {
    // Processor and graphics card, then the fans of the four profiles.
    let cases = [
        (45.0, 40.0, [25, 30, 43, 100]),
        (50.0, 60.0, [30, 47, 70, 100]),
        (75.0, 50.0, [56, 75, 100, 100]),
        (60.0, 85.0, [80, 93, 100, 100]),
        (95.0, 40.0, [100, 100, 100, 100]),
    ];
    for (cpu, gpu, expected) in cases {
        for (profile, fans) in Catalog.built_in().iter().zip(expected) {
            let mut rig = Rig::case_fans(Rig::profile(&profile.id).config);
            let decision = rig.pass(chips(cpu, gpu));
            assert_eq!((decision.status, decision.duties[&1]), (Normal, fans), "{} at {cpu} and {gpu}", profile.id);
            if profile.id == "max" {
                assert!(decision.reason.is_empty() && decision.follows.is_empty());
                continue;
            }
            let hotter = if cpu > gpu { ids::CPU_TEMPERATURE } else { ids::GPU_TEMPERATURE };
            assert!((0..=6).all(|channel| decision.follows[&channel] == hotter), "{:?}", decision.follows);
            assert!(decision.reason.is_empty(), "{decision:?}");
        }
    }
    // The processor alone is enough. Many PCs have no graphics card that can be read.
    let mut rig = Rig::case_fans(Rig::profile("balanced").config);
    let decision = rig.passes(60, Readings { cpu: Some(75.0), ..NOTHING });
    assert_eq!((decision.duties[&1], decision.reason.as_str()), (75, ""));
}

#[test]
fn air_cooling_only_suppresses_the_warning_for_a_plain_coolant_sensor_never_seen_since_reset() {
    let mut rig = Rig::case_fans(Rig::profile("balanced").config);
    let air = chips(50.0, 60.0);
    assert!(rig.pass(air).reason.is_empty());
    // Remember coolant even if it was only seen during a critical pass.
    assert_eq!(rig.pass(coolant(55.0)).status, Critical);
    let gone = rig.passes(60, air);
    assert_eq!(gone.status, Normal);
    assert_eq!(gone.follows[&1], ids::GPU_TEMPERATURE);
    assert!(gone.reason.starts_with("There is no coolant temperature"));
    rig.controller.reset();
    assert!(rig.pass(air).reason.is_empty());
    rig.config = with_fans(curve("cooler:OTHER/coolant", &[(30.0, 20), (50.0, 100)]));
    assert!(!rig.pass(air).reason.is_empty());
}

/// Without coolant and without PawnIO, which reads the temperature of the processor.
fn without_pawnio(load: Option<f64>, gpu: f64) -> Readings {
    Readings { load, gpu: Some(gpu), ..NOTHING }
}

/// From the fourth check of the cooling: the graphics card was cool, nobody knew the temperature of the processor, and the fans ran at their
/// lowest speed while it was at 100%.
#[test]
fn without_a_cpu_temperature_its_load_counts() {
    // The load and the graphics card, then the fans of the four profiles, and what decides.
    let cases = [
        (0.0, 38.0, [25, 30, 43, 100], ids::CPU_LOAD),
        (10.0, 38.0, [28, 39, 57, 100], ids::CPU_LOAD),
        (25.0, 38.0, [42, 60, 85, 100], ids::CPU_LOAD),
        // Every core of a processor with two threads per core.
        (50.0, 38.0, [90, 100, 100, 100], ids::CPU_LOAD),
        (100.0, 38.0, [90, 100, 100, 100], ids::CPU_LOAD),
        (10.0, 80.0, [68, 85, 100, 100], ids::GPU_TEMPERATURE),
        // Nobody has seen such a load, but it does no harm.
        (1e300, 38.0, [90, 100, 100, 100], ids::CPU_LOAD),
        (-5.0, 38.0, [25, 30, 43, 100], ids::CPU_LOAD),
    ];
    for (load, gpu, expected, follows) in cases {
        for (profile, fans) in Catalog.built_in().iter().zip(expected) {
            let mut rig = Rig::case_fans(Rig::profile(&profile.id).config);
            let decision = rig.pass(without_pawnio(Some(load), gpu));
            assert_eq!((decision.status, decision.duties[&1]), (Normal, fans), "{} at {load}% and {gpu} °C", profile.id);
            if profile.id != "max" {
                assert!((0..=6).all(|channel| decision.follows[&channel] == follows), "{:?}", decision.follows);
                assert_eq!(
                    decision.reason,
                    "There is no coolant temperature, and the CPU temperature cannot be read, so the CPU load is used instead, or the GPU \
                     if that is hotter, with a curve for air."
                );
            }
        }
    }
    // It is enough without a graphics card too.
    assert_eq!(Rig::case_fans(Rig::profile("balanced").config).fan(Readings { load: Some(25.0), ..NOTHING }), 60);
}

/// What was right before is the same now, and nothing has become slower.
#[test]
fn the_load_changes_nothing_when_the_temperature_is_known_and_never_makes_a_fan_slower() {
    let fan = |readings| Rig::case_fans(Rig::profile("balanced").config).pass(readings);
    let points: Vec<_> = Catalog.built_in()[1].fans.points.iter().map(|point| (point.temperature, point.percent)).collect();
    for load in (0..=100).step_by(5).map(f64::from) {
        for gpu in (30..=90).step_by(5).map(f64::from) {
            let by_card = drawn(&points, 30.0 + (gpu - 45.0) * 0.4).round() as u8;
            assert!(fan(without_pawnio(Some(load), gpu)).duties[&1] >= by_card, "{load}% and {gpu} °C");
            for cpu in [40.0, 65.0, 90.0] {
                assert_eq!(fan(Readings { load: Some(load), ..chips(cpu, gpu) }), fan(chips(cpu, gpu)), "{cpu}, {load}% and {gpu} °C");
            }
        }
    }
}

/// A program that starts, or a page that loads.
#[test]
fn a_load_that_lasts_for_a_second_or_two_is_no_surge() {
    let idle = without_pawnio(Some(3.0), 38.0);
    let busy = without_pawnio(Some(100.0), 38.0);
    for seconds in [1, 2] {
        let mut rig = Rig::case_fans(Rig::profile("balanced").config);
        let quiet = rig.passes(60, idle).duties[&1];
        let speeds: Vec<_> = (0..30).map(|second| rig.fan(if second < seconds { busy } else { idle })).collect();
        assert!(quiet == 33 && *speeds.iter().max().unwrap() <= quiet + 14, "{seconds} s: {speeds:?}");
    }
    // Again and again, a second in every eight. It is averaged just like a chip that gets as warm as that load means.
    let speeds = |idle, busy| {
        let mut rig = Rig::case_fans(Rig::profile("balanced").config);
        (0..240).map(|i| rig.fan(if i % 8 == 0 { busy } else { idle })).collect::<Vec<_>>()
    };
    let by_load = speeds(idle, busy);
    assert_eq!(by_load, speeds(chips(47.7, 38.0), chips(90.0, 38.0)));
    let (low, high) = (by_load[60..].iter().min().unwrap(), by_load[60..].iter().max().unwrap());
    assert!(high - low <= 2 && *high <= 55, "{low} to {high}");
    // One that lasts is a real one.
    let mut rig = Rig::case_fans(Rig::profile("balanced").config);
    rig.passes(60, idle);
    assert!(rig.passes(20, busy).duties[&1] >= 95 && rig.passes(40, busy).duties[&1] == 100);
}

/// The load is the difference between two looks at it, so the first look has none. noCUE has set everything to full speed just before that.
/// It stays so without an alarm, and without the slow way down that follows one.
#[test]
fn at_the_start_the_processor_may_be_unknown_for_a_moment() {
    let mut rig = Rig::case_fans(Rig::profile("balanced").config);
    for start in 0..2 {
        for pass in 0..10 {
            let decision = rig.pass(if pass < 4 { NOTHING } else { without_pawnio(None, 38.0) });
            assert_all(100, &decision);
            assert_eq!((decision.status, decision.reason.as_str(), decision.follows.len()), (Normal, "", 0), "{start}, {pass}");
        }
        assert_eq!(rig.fan(without_pawnio(Some(10.0), 38.0)), 39);
        rig.controller.reset();
    }
    // Once it has been there, it is waited for like any other sensor.
    let good = rig.pass(without_pawnio(Some(10.0), 38.0));
    assert_eq!([(); 2].map(|()| rig.pass(without_pawnio(None, 38.0))), [good.clone(), good]);
    assert_eq!(rig.pass(without_pawnio(None, 38.0)).status, Failsafe);
}

/// The sensors are read by somebody else, who can be late.
#[test]
fn one_or_two_passes_without_the_chips_change_nothing() {
    let mut rig = Rig::case_fans(Rig::profile("balanced").config);
    let good = rig.passes(5, chips(60.0, 50.0));
    // The load is at 100% in between, but a temperature that was there a moment ago says more.
    for gap in [[NOTHING; 2], [without_pawnio(Some(100.0), 50.0); 2]] {
        assert_eq!(gap.map(|readings| rig.pass(readings)), [good.clone(), good.clone()]);
        assert_eq!(rig.pass(chips(60.0, 50.0)), good);
    }
    let gone = rig.passes(3, without_pawnio(Some(100.0), 50.0));
    assert!(gone.follows[&1] == ids::CPU_LOAD && gone.duties[&1] > good.duties[&1], "{gone:?}");
    assert_eq!(rig.passes(3, NOTHING).status, Failsafe);
}

/// Whoever lets a fan follow the graphics card does not go by the processor, so it does not matter that nobody knows anything about that.
#[test]
fn a_fan_that_follows_the_graphics_card_needs_no_processor() {
    let own = [(1, curve(ids::GPU_TEMPERATURE, &[(30.0, 20), (80.0, 70)])), (2, curve(ids::GPU_LOAD, &[(0.0, 25), (100.0, 75)]))];
    let mut rig = Rig::case_fans(with(fixed(40), fixed(60), &own));
    for _ in 0..12 {
        let decision = rig.pass(without_pawnio(None, 50.0));
        assert_eq!((decision.status, decision.duties[&1], decision.duties[&2], decision.duties[&3]), (Normal, 40, 35, 40));
        assert_eq!(decision.follows, [(1, ids::GPU_TEMPERATURE.into()), (2, ids::GPU_TEMPERATURE.into())].into());
        assert_eq!(decision.reason, "The GPU load cannot be read, so the GPU temperature is used instead, with a curve for air.");
    }
    // Where something else is known, the hotter one of both counts, as for every other fan.
    let decision = rig.pass(without_pawnio(Some(100.0), 50.0));
    assert_eq!((decision.duties[&1], decision.follows[&2].as_str()), (40, ids::CPU_LOAD));
}

#[test]
fn the_reason_says_that_the_load_is_used_and_why() {
    let own = [(1, curve(ids::CPU_TEMPERATURE, &[(30.0, 20), (90.0, 80)])), (2, curve("hub:ONE/probe1", &[(20.0, 10), (40.0, 35)]))];
    let reason = |fans, own: &[(u8, ChannelRule)]| {
        let mut rig = Rig::case_fans(with(fans, fixed(60), own));
        rig.pass(without_pawnio(Some(20.0), 40.0)).reason
    };
    let instead = "so the CPU load is used instead, or the GPU if that is hotter, with a curve for air.";
    assert_eq!(reason(fixed(40), &own[..1]), format!("The CPU temperature cannot be read, {instead}"));
    assert_eq!(reason(fixed(40), &own[1..]), format!("The CPU temperature and the probe cannot be read, {instead}"));
    assert_eq!(
        reason(steady_curve(), &own),
        format!(
            "There is no coolant temperature, and the CPU temperature cannot be read, {instead} The CPU temperature and the probe cannot be \
             read, {instead}"
        )
    );
}

/// Chosen in the very second in which the sensor said nothing.
#[test]
fn a_new_curve_can_go_by_what_its_sensor_said_a_moment_ago() {
    let mut rig = Rig::case_fans(Rig::profile("balanced").config);
    rig.pass(coolant(40.0));
    rig.config = with_fans(steady_curve());
    let decision = rig.pass(NOTHING);
    assert_eq!((decision.duties[&1], decision.follows[&1].as_str(), decision.reason.as_str()), (60, ids::COOLANT, ""));
}

/// A burst on the chip that was the cooler one until then is smoothed like any other.
#[test]
fn it_does_not_matter_which_of_the_two_chips_is_the_hotter_one() {
    let speeds = |burst: fn(f64) -> Readings| {
        let mut rig = Rig::case_fans(Rig::profile("balanced").config);
        rig.passes(60, burst(50.0));
        (0..20).map(|second| rig.fan(burst(if second % 10 < 3 { 90.0 } else { 50.0 }))).collect::<Vec<_>>()
    };
    let one = speeds(|cpu| chips(cpu, 45.0));
    assert!(one[2] > 45 && one[2] < 60, "{one:?}");
    // The processor is the hotter one here until the graphics card has its burst.
    assert_eq!(one, speeds(|gpu| chips(50.0, if gpu > 50.0 { gpu } else { 45.0 })));
}

#[test]
fn case_fans_can_follow_the_coolant_of_a_cooler_somewhere_else() {
    let mut rig = Rig::case_fans(Rig::profile("balanced").config);
    let decision = rig.pass(coolant(40.0).cpu(95.0));
    assert_eq!((decision.status, decision.reason.as_str(), decision.duties[&1]), (Normal, "", 65));
    assert_eq!(decision.follows[&1], ids::COOLANT);
    // That cooler drops out: two passes as before, and then the chip steps in. It is no failure.
    for _ in 0..2 {
        assert_eq!(rig.pass(chips(95.0, 40.0)), decision);
    }
    let without = rig.pass(chips(95.0, 40.0));
    assert_eq!((without.status, without.duties[&1], without.follows[&1].as_str()), (Normal, 75, ids::CPU_TEMPERATURE));
    assert!(without.reason.starts_with("There is no coolant temperature"));
}

#[test]
fn case_fans_with_a_missing_sensor_follow_the_hotter_chip_with_the_balanced_curve() {
    let mut rig = Rig::case_fans(with(
        curve("hub:ONE/probe1", &[(20.0, 10), (40.0, 35)]),
        fixed(60),
        &[(2, curve(ids::GPU_LOAD, &[(0.0, 60), (99.0, 90)]))],
    ));
    let decision = rig.pass(Readings { cpu: Some(45.0), ..NOTHING });
    assert_eq!((decision.duties[&1], decision.duties[&2]), (30, 60));
    assert_eq!(
        decision.reason,
        "The GPU load and the probe cannot be read, so the hotter of CPU and GPU is used instead, with a curve for air."
    );
    // A desktop where windows open: a second at 85 °C in every eight. It is averaged as for any other curve over a chip.
    let speeds: Vec<_> = (0..240).map(|i| rig.fan(chips(if i % 8 == 0 { 85.0 } else { 45.0 }, 40.0))).skip(60).collect();
    let (low, high) = (speeds.iter().min().unwrap(), speeds.iter().max().unwrap());
    assert!(high - low <= 2 && *high <= 50, "{low} to {high}");
}

/// A cool graphics card is as good as nothing, because it says nothing about the processor.
#[test]
fn case_fans_with_nothing_to_go_by_run_at_full_speed() {
    for readings in [NOTHING, without_pawnio(None, 38.0)] {
        let mut rig = Rig::case_fans(Rig::profile("balanced").config);
        assert_all(100, &rig.passes(10, readings));
        for _ in 0..4 {
            let decision = rig.pass(readings);
            assert_all(100, &decision);
            assert_eq!((decision.status, decision.follows.len()), (Failsafe, 0));
            assert_eq!(
                decision.reason,
                "There is no coolant temperature, and nothing else says how hot the CPU is, so what follows it runs at full speed. Choose \
                 another sensor for that curve."
            );
        }
        // They come down gently once there is something.
        assert_eq!([rig.fan(chips(45.0, 45.0)), rig.fan(chips(45.0, 45.0))], [99, 98]);
    }
}

/// Full speed for safety is not what the rule said, so there is nothing to wait for after it, and the reason is there at once.
#[test]
fn what_steps_in_after_full_speed_for_safety_does_so_at_once() {
    let mut rig = Rig::new(with_fans(curve(ids::CPU_TEMPERATURE, &[(30.0, 20), (90.0, 80)])));
    rig.pass(coolant(30.0).cpu(60.0));
    assert_all(100, &rig.pass(coolant(52.0)));
    let decision = rig.pass(coolant(40.0));
    assert_eq!((decision.duties[&1], decision.follows[&1].as_str(), decision.reason.is_empty()), (99, ids::COOLANT, false));
}

/// Whoever measured it: when the coolant is that hot, all air that can be moved helps.
#[test]
fn critical_coolant_of_another_cooler_sends_case_fans_to_full_speed_too() {
    let mut rig = Rig::case_fans(with(fixed(20), fixed(60), &[]));
    assert_eq!(rig.pass(coolant(51.9)).status, Normal);
    for next in [coolant(48.0), NOTHING, chips(50.0, 50.0), coolant(47.1)] {
        let decision = rig.pass(coolant(52.0));
        assert_eq!(decision.status, Critical);
        assert!(decision.reason.starts_with("The coolant reached 52 °C"));
        assert_all(100, &decision);
        assert!(decision.follows.is_empty());
        // The host owns the hold on the individual cooler. The next reading might come from another one.
        let after = rig.pass(next);
        assert_eq!((after.status, after.duties[&1], after.reason.as_str()), (Normal, 99, ""));
    }
}

// Which rule, which sensor

/// The closest rule wins: that of the channel, then the number alone from the time when noCUE knew only one controller, then that of the
/// device, then that of the profile.
#[test]
fn every_channel_gets_the_rule_that_is_closest_to_it() {
    let mut rig = Rig::new(with(fixed(20), fixed(60), &[(2, fixed(30)), (0, fixed(31))]));
    let overrides = &mut rig.config.profiles[0].overrides;
    overrides.insert(DEVICE.into(), fixed(40));
    overrides.insert(channel_key(DEVICE, "3"), fixed(50));
    overrides.insert(channel_key("other:DEVICE", "4"), fixed(99));
    overrides.insert("other:DEVICE".into(), fixed(98));
    let expected = [(0, 60), (1, 40), (2, 30), (3, 50), (4, 40), (5, 40), (6, 40)].into();
    assert_eq!(rig.pass(coolant(30.0)).duties, expected);
    // A rule for the pump itself. Its minimum holds all the same.
    rig.config.profiles[0].overrides.insert(channel_key(DEVICE, "0"), fixed(80));
    assert_eq!(rig.pass(coolant(30.0)).duties[&0], 80);
    rig.config.profiles[0].overrides.insert(channel_key(DEVICE, "0"), curve(ids::COOLANT, &[(20.0, 0), (60.0, 10)]));
    assert_eq!(rig.pass(coolant(30.0)).duties[&0], 50);

    // A fan with a serial number is known by that, whatever its place in the chain is today.
    rig.config.profiles[0].overrides.insert(channel_key(DEVICE, "SERIAL"), fixed(77));
    let channels = [CoolingChannel { key: "SERIAL".into(), ..channel(6, ChannelKind::Fan) }];
    let decision = rig.controller.decide(&rig.config, controlled(&channels), &coolant(30.0).snapshot(rig.now));
    assert_eq!(decision.duties, [(6, 77)].into());
}

/// The load jumps from second to second, so it is averaged like the temperature of a chip.
#[test]
fn a_curve_can_follow_a_load() {
    let own = [(2, curve(ids::GPU_LOAD, &[(0.0, 25), (100.0, 75)]))];
    let mut rig = Rig::new(with(curve(ids::CPU_LOAD, &[(0.0, 20), (100.0, 100)]), fixed(60), &own));
    let at = |cpu: f64, gpu: f64| {
        let mut snapshot = coolant(35.0).and(ids::CPU_LOAD, cpu);
        snapshot.values.insert(ids::GPU_LOAD.into(), gpu);
        snapshot
    };
    // A load of zero is a reading like any other.
    let decision = rig.pass_with(at(0.0, 0.0));
    assert_eq!((decision.duties[&1], decision.duties[&2], decision.reason.as_str()), (20, 25, ""));
    assert_eq!(
        decision.follows,
        [(1, ids::CPU_LOAD), (2, ids::GPU_LOAD), (3, ids::CPU_LOAD), (4, ids::CPU_LOAD), (5, ids::CPU_LOAD), (6, ids::CPU_LOAD)]
            .map(|(channel, id)| (channel, id.to_owned()))
            .into()
    );
    let speeds: Vec<_> = (0..240).map(|i| rig.fan_with(at(if i % 8 == 0 { 100.0 } else { 5.0 }, 0.0))).skip(60).collect();
    let (low, high) = (speeds.iter().min().unwrap(), speeds.iter().max().unwrap());
    assert!(high - low <= 5 && *high <= 55, "{low} to {high}");
    assert_eq!((0..60).map(|_| rig.pass_with(at(100.0, 100.0))).last().map(|d| (d.duties[&1], d.duties[&2])), Some((100, 75)));
    // The rules come first, whatever the load says.
    let mut hot = at(0.0, 0.0);
    hot.values.insert(ids::COOLANT.into(), 52.0);
    assert_all(100, &rig.pass_with(hot));
}

#[test]
fn every_channel_says_which_sensor_it_follows() {
    let own = [(1, curve(ids::CPU_TEMPERATURE, &[(40.0, 20), (80.0, 60)])), (5, fixed(35))];
    let mut rig = Rig::new(with(steady_curve(), fixed(60), &own));
    let expected = [(1, ids::CPU_TEMPERATURE), (2, ids::COOLANT), (3, ids::COOLANT), (4, ids::COOLANT), (6, ids::COOLANT)];
    let expected = expected.map(|(channel, sensor)| (channel, sensor.to_owned())).into();
    assert_eq!(rig.pass(coolant(30.0).cpu(50.0)).follows, expected);
    // Held duties still go back to them. At full speed for safety nothing is followed.
    assert_eq!([rig.pass(NOTHING), rig.pass(NOTHING)].map(|decision| decision.follows), [expected.clone(), expected]);
    assert!(rig.pass(NOTHING).follows.is_empty() && rig.pass(coolant(60.0)).follows.is_empty());
}

/// The app shows Failsafe as an alarm. So it must be there when a missing sensor is why everything is at full speed, and not when a fan is
/// still slower, or when the user has chosen full speed.
#[test]
fn full_speed_everywhere_for_want_of_a_sensor_is_a_failsafe() {
    let lost = || curve("somewhere", &[(30.0, 20), (90.0, 80)]);
    let mut rig = Rig::case_fans(with(lost(), lost(), &[]));
    let decision = rig.passes(11, NOTHING);
    assert_all(100, &decision);
    assert_eq!(
        (decision.status, decision.reason.as_str()),
        (
            Failsafe,
            "A sensor of a cooling curve cannot be read, and nothing else says how hot the CPU is, so what follows it runs at full speed. \
             Choose another sensor for that curve."
        )
    );

    // Another fan is at full speed because of its curve. All together it is still a failure, and then no sensor is named.
    let mut rig = Rig::case_fans(with(lost(), fixed(100), &[(2, curve(ids::MEMORY_LOAD, &[(10.0, 20), (90.0, 100)]))]));
    let decision = (0..11).map(|_| rig.pass_with(NOTHING.and(ids::MEMORY_LOAD, 95.0))).last().unwrap();
    assert_all(100, &decision);
    assert_eq!((decision.status, decision.follows.len()), (Failsafe, 0));

    let mut rig = Rig::case_fans(with(lost(), fixed(100), &[(2, fixed(99))]));
    let decision = rig.passes(11, NOTHING);
    assert!(decision.status == Normal && !decision.reason.is_empty(), "{decision:?}");
    let decision = Rig::profile("max").pass(coolant(30.0));
    assert_all(100, &decision);
    assert_eq!((decision.status, decision.reason.as_str()), (Normal, ""));
}

// Rule 3: critical temperature

#[test]
fn critical_starts_at_the_limit_and_ends_five_degrees_lower() {
    let mut rig = Rig::new(with(fixed(30), fixed(60), &[]));
    assert_eq!(rig.pass(coolant(51.9)).status, Normal);
    for temperature in [52.0, 70.0, 51.0, 47.1] {
        let hot = rig.pass(coolant(temperature));
        assert_eq!(hot.status, Critical);
        assert_eq!(
            hot.reason,
            "The coolant reached 52 °C, so everything runs at full speed until it is down to 47 °C. Check that the pump and all fans are turning."
        );
        assert_all(100, &hot);
    }
    let cool = rig.pass(coolant(47.0));
    assert_eq!((cool.status, cool.duties[&1], cool.duties[&0]), (Normal, 99, 99));
    assert_eq!(rig.pass(coolant(51.9)).status, Normal);
}

/// From the review: raising the limit while the coolant was critical ended full speed at that very temperature.
#[test]
fn a_critical_phase_ends_below_the_lowest_limit_that_was_reached() {
    let mut rig = Rig::new(CoolingConfig { critical_coolant: 48.0, ..with(fixed(0), fixed(50), &[]) });
    assert_eq!(rig.pass(coolant(48.0)).status, Critical);
    rig.config.critical_coolant = 55.0;
    for temperature in [48.0, 54.0, 43.1] {
        let hot = rig.pass(coolant(temperature));
        assert_eq!(hot.status, Critical, "{temperature}");
        assert!(hot.reason.starts_with("The coolant reached 48 °C, so everything runs at full speed until it is down to 43 °C."));
    }
    assert_eq!(rig.pass(coolant(43.0)).status, Normal);

    // The next time the new limit counts, and one that is lowered on the way counts as soon as the coolant is above it.
    assert_eq!([54.9, 55.0, 50.1].map(|temperature| rig.pass(coolant(temperature)).status), [Normal, Critical, Critical]);
    rig.config.critical_coolant = 46.0;
    assert_eq!([46.0, 41.1, 41.0].map(|temperature| rig.pass(coolant(temperature)).status), [Critical, Critical, Normal]);
}

/// From the safety review. The host used to answer alone while the coolant was critical, so the engine did not know that the fans had been
/// at full speed, and dropped them from 100% to 0% in one step. Now it is asked on every pass.
#[test]
fn after_a_critical_phase_the_fans_come_down_gently_whatever_the_profile() {
    let mut rig = Rig::new(with(fixed(0), fixed(50), &[]));
    let speeds = [30.0, 52.0, 50.0, 48.0, 47.0, 46.0].map(|temperature| rig.fan(coolant(temperature)));
    assert_eq!(speeds, [0, 100, 100, 100, 99, 98]);
}

/// Also from the review: a new speed for the fans, chosen while the coolant was critical, was a jump from 100% to 0% at the end of it.
#[test]
fn a_change_of_the_profile_during_a_critical_phase_is_no_jump_after_it() {
    let mut rig = Rig::new(with(fixed(5), fixed(50), &[]));
    assert_eq!([rig.fan(coolant(30.0)), rig.fan(coolant(52.0))], [5, 100]);
    rig.config = with(fixed(0), fixed(50), &[]);
    assert_eq!([48.0, 47.0, 46.0].map(|temperature| rig.fan(coolant(temperature))), [100, 99, 98]);
}

/// 60 °C counts as the most that such a cooler endures.
#[test]
fn the_limit_is_kept_between_45_and_55_even_in_raw_settings() {
    for (asked, used) in [(10.0, 45.0), (60.0, 55.0), (1000.0, 55.0), (f64::NAN, 52.0), (f64::INFINITY, 52.0), (48.0, 48.0)] {
        let mut rig = Rig::new(CoolingConfig { critical_coolant: asked, ..with_fans(fixed(30)) });
        assert_eq!(rig.pass(coolant(used - 0.1)).status, Normal, "{asked}");
        assert_eq!(rig.pass(coolant(used)).status, Critical, "{asked}");
    }
    let mut rig = Rig::new(CoolingConfig { critical_coolant: 53.5, ..with_fans(fixed(30)) });
    assert!(
        rig.pass(coolant(54.0))
            .reason
            .starts_with("The coolant reached 53.5 °C, so everything runs at full speed until it is down to 48.5 °C.")
    );
}

#[test]
fn losing_the_coolant_reading_while_critical_changes_nothing() {
    let mut rig = Rig::profile("balanced");
    let hot = rig.pass(coolant(56.0));
    assert_eq!(hot.status, Critical);
    for _ in 0..5 {
        assert_eq!(rig.pass(NOTHING), hot);
    }
}

#[test]
fn an_endless_temperature_is_critical() {
    let decision = Rig::profile("balanced").pass(coolant(f64::INFINITY));
    assert_eq!(decision.status, Critical);
    assert_all(100, &decision);
}

#[test]
fn an_empty_snapshot_is_a_pass_without_readings() {
    let decision = Controller::default().decide(&CoolingConfig::default(), controlled(&cooler()), &SensorSnapshot::default());
    assert_eq!(decision, Rig::profile("balanced").pass(Readings::default()));
}
