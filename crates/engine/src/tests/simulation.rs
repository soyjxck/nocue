// SPDX-License-Identifier: GPL-3.0-or-later
//! The controller with a simple model of the cooler. The model is made up of plausible numbers and has a pump that always works, so what it
//! says about temperatures is a guide and no promise. Nothing here says what the fans sound like.
use std::ops::RangeInclusive;

use nocue_core::{
    config::{CRITICAL_COOLANT, CoolingConfig, RuleKind},
    cooling::ProfileCatalog,
    state::CoolingStatus::{self, Critical, Failsafe, Normal},
};

use super::{Any, NOTHING, Rig, coolant, fixed, with};
use crate::Catalog;

const LOAD_STARTS: usize = 60;
const LOAD_ENDS: usize = LOAD_STARTS + 1800;
const SENSOR_FAILS: usize = LOAD_ENDS + 600;
const END: usize = SENSOR_FAILS + 60;

#[derive(Debug)]
struct Second {
    coolant: f64,
    fan: i32,
    pump: i32,
    status: CoolingStatus,
}

/// How warm the coolant is a second later.
///
/// A 360 mm radiator holding 2.5 kJ per degree. It gives off 3 W per degree with still fans and 23 W per degree at full speed, a little
/// less with a slow pump.
pub fn a_second_later(coolant: f64, watts: f64, fan: f64, pump: f64, room: f64) -> f64 {
    let per_degree = (3.0 + 20.0 * (fan / 100.0).powf(0.7)) * (0.85 + 0.15 * pump / 100.0);
    coolant + (watts - per_degree * (coolant - room)) / 2500.0
}

/// Idle, half an hour with 250 W, idle again, and then the coolant sensor fails. It is off by up to 0.1 °C and rounds to tenths, as the real
/// one does.
fn run(config: CoolingConfig, room: f64) -> Vec<Second> {
    let mut any = Any(5);
    let mut rig = Rig::new(config);
    let (mut temperature, mut fan, mut pump) = (room + 3.5, 100, 100);
    (0..END)
        .map(|time| {
            let watts = if (LOAD_STARTS..LOAD_ENDS).contains(&time) { 250.0 } else { 45.0 };
            temperature = a_second_later(temperature, watts, f64::from(fan), f64::from(pump), room);
            let seen = ((temperature + any.between(-0.1, 0.1)) * 10.0).round() / 10.0;
            let decision = rig.pass(if time < SENSOR_FAILS { coolant(seen) } else { NOTHING });
            (fan, pump) = (i32::from(decision.duties[&1]), i32::from(decision.duties[&0]));
            assert!((1..=6).all(|channel| i32::from(decision.duties[&channel]) == fan));
            Second { coolant: temperature, fan, pump, status: decision.status }
        })
        .collect()
}

fn hottest(log: &[Second]) -> f64 {
    log.iter().map(|s| s.coolant).fold(0.0, f64::max)
}

/// `idle` is the speed before the load, `loaded` the one at the end of it, and `settled` the temperature that goes with that.
fn check(profile: &str, room: f64, idle: RangeInclusive<i32>, loaded: RangeInclusive<i32>, settled: f64) {
    let config = Rig::profile(profile).config;
    let fans = Catalog.resolve(&config).fans;
    let log = run(config, room);
    for (time, second) in log.iter().enumerate().filter(|(time, _)| time % 120 == 0) {
        println!("{time:4} s  {second:?}");
    }
    let off_curve = |second: &Second| {
        let curve = if fans.kind == RuleKind::Fixed { 100 } else { i32::from(Catalog.evaluate(&fans.points, second.coolant)) };
        second.fan - curve
    };
    let steps = |log: &[Second]| log.windows(2).map(|pair| pair[1].fan - pair[0].fan).collect::<Vec<_>>();

    assert!(log[10..LOAD_STARTS].iter().all(|s| idle.contains(&s.fan)), "{:?}", log[LOAD_STARTS - 1]);

    // Load: always on the curve. While it gets warmer the fans never slow down.
    let load = &log[LOAD_STARTS..LOAD_ENDS];
    assert!(load.iter().all(|s| (-2..=2).contains(&off_curve(s))));
    let top = load.iter().position(|s| s.coolant >= hottest(load) - 0.3).unwrap();
    assert!(top > 200 && steps(&load[..top]).iter().all(|step| (0..=3).contains(step)), "{:?}", steps(&load[..top]));
    // Once it has settled, it is one point more or less now and then.
    assert_eq!((load.last().unwrap().coolant.round(), hottest(load).round()), (settled, settled));
    assert!(steps(&load[top..]).iter().all(|step| (-1..=1).contains(step)));
    let end = &load[1200..];
    assert!(end.iter().all(|s| loaded.contains(&s.fan)) && steps(end).iter().filter(|step| **step != 0).count() <= 20);

    // Idle again: down in single points, still helping half a minute later, and as quiet as before in the end.
    let after = &log[LOAD_ENDS..SENSOR_FAILS];
    assert!(after.iter().all(|s| (-2..=5).contains(&off_curve(s))));
    assert!(steps(after).iter().all(|step| (-1..=1).contains(step)));
    assert!(after[30].fan >= (idle.end() + 5).min(100), "half a minute after the load the coolant is still warm");
    assert!(after.last().unwrap().fan <= *idle.end());
    assert!(log[..SENSOR_FAILS].iter().all(|s| s.status == Normal));

    // The sensor fails: two passes as before, then everything at full speed for good.
    let last = &log[SENSOR_FAILS - 1];
    assert!(log[SENSOR_FAILS..SENSOR_FAILS + 2].iter().all(|s| (s.fan, s.pump, s.status) == (last.fan, last.pump, Normal)));
    assert!(log[SENSOR_FAILS + 2..].iter().all(|s| (s.fan, s.pump, s.status) == (100, 100, Failsafe)));
    assert!(log.iter().all(|s| (50..=100).contains(&s.pump)));
}

// A normal room and a hot one. The temperatures are also in the comment on the built-in profiles.

#[test]
fn quiet_through_half_an_hour_of_load() {
    check("quiet", 24.0, 25..=26, 49..=51, 41.0);
    check("quiet", 35.0, 40..=41, 85..=87, 47.0);
}

#[test]
fn balanced_through_half_an_hour_of_load() {
    check("balanced", 24.0, 30..=31, 59..=62, 39.0);
    check("balanced", 35.0, 57..=60, 93..=96, 46.0);
}

#[test]
fn performance_through_half_an_hour_of_load() {
    check("performance", 24.0, 38..=39, 74..=77, 37.0);
    check("performance", 35.0, 81..=84, 100..=100, 46.0);
}

#[test]
fn max_through_half_an_hour_of_load() {
    check("max", 24.0, 100..=100, 100..=100, 35.0);
    check("max", 35.0, 100..=100, 100..=100, 46.0);
}

/// From the review: with still fans, the slowest pump there is and a hot room, only the critical limit is left. While up to 60 °C could be
/// chosen for it, the coolant went there, and that is the most such a cooler endures.
#[test]
fn with_the_slowest_settings_the_limit_holds() {
    for (chosen, limit) in [(CoolingConfig::default().critical_coolant, 52.0), (60.0, *CRITICAL_COOLANT.end())] {
        let log = run(CoolingConfig { critical_coolant: chosen, ..with(fixed(0), fixed(0), &[]) }, 35.0);
        let (hottest, critical) = (hottest(&log), log.iter().filter(|s| s.status == Critical).count());
        println!("limit {limit}: up to {hottest:.2} °C, critical for {critical} s");
        assert!(critical > 100 && (limit - 0.5..limit + 0.5).contains(&hottest), "{hottest} °C, critical for {critical} s");
        assert!(log.iter().all(|s| s.status == Normal || (s.fan, s.pump) == (100, 100)));
    }
}
