// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{
    config::{ChannelRule, CoolingConfig, CoolingProfile, CurvePoint, RuleKind},
    cooling::ProfileCatalog,
    sensor::ids,
};

use super::{Any, drawn, fixed, telling_temperatures};
use crate::{Catalog, rules};

const CATALOG: Catalog = Catalog;

fn speed(points: &[CurvePoint], temperature: f64) -> u8 {
    CATALOG.evaluate(points, temperature)
}

fn point(temperature: f64, percent: u8) -> CurvePoint {
    CurvePoint::new(temperature, percent)
}

/// What a rule runs at when nothing smooths it.
fn plain(rule: &ChannelRule, temperature: f64) -> u8 {
    if rule.kind == RuleKind::Fixed { rule.fixed_percent } else { speed(&rule.points, temperature) }
}

#[test]
fn there_are_four_profiles_in_order_and_all_but_max_follow_the_coolant() {
    let all = CATALOG.built_in();
    assert_eq!(all.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["quiet", "balanced", "performance", "max"]);
    for profile in all {
        assert!(profile.built_in && profile.overrides.is_empty());
        for rule in [&profile.pump, &profile.fans] {
            if profile.id == "max" {
                assert_eq!((rule.kind, rule.fixed_percent), (RuleKind::Fixed, 100));
            } else {
                assert_eq!((rule.kind, rule.sensor_id.as_str()), (RuleKind::Curve, ids::COOLANT));
            }
        }
    }
}

#[test]
fn the_curves_are_quiet_at_idle_and_at_full_speed_by_50_degrees() {
    for profile in CATALOG.built_in().iter().filter(|p| p.id != "max") {
        assert!((20..=45).contains(&speed(&profile.fans.points, 30.0)));
        assert!((50..=100).contains(&speed(&profile.pump.points, 20.0)));
        assert_eq!((speed(&profile.fans.points, 50.0), speed(&profile.pump.points, 50.0)), (100, 100));
    }
}

#[test]
fn each_is_at_least_as_fast_as_the_one_before_and_none_ever_falls() {
    for pick in [|p: &CoolingProfile| p.fans.clone(), |p: &CoolingProfile| p.pump.clone()] {
        let rules: Vec<_> = CATALOG.built_in().iter().map(pick).collect();
        let at = |temperature: f64| rules.iter().map(|rule| plain(rule, temperature)).collect::<Vec<_>>();
        let mut before = at(14.9);
        for tenth in 150..=600 {
            let now = at(f64::from(tenth) / 10.0);
            assert!(now.is_sorted(), "{now:?} at {tenth} tenths");
            assert!(before.iter().zip(&now).all(|(before, now)| before <= now), "{before:?} to {now:?} at {tenth} tenths");
            before = now;
        }
    }
}

#[test]
fn they_are_already_clean() {
    // The rules would change a point that is out of range, out of order or falling.
    for profile in CATALOG.built_in() {
        assert_eq!(rules::profile(profile.clone()), CoolingProfile { built_in: false, ..profile.clone() });
    }
}

#[test]
fn resolve_prefers_the_users_profiles_and_falls_back_to_balanced() {
    let own = |id: &str| CoolingProfile { id: id.into(), name: format!("Own {id}"), fans: fixed(1), ..Default::default() };
    let resolve = |id: &str| {
        let profiles = vec![own(""), own("mine"), own("quiet")];
        CATALOG.resolve(&CoolingConfig { active_profile_id: id.into(), profiles, ..Default::default() }).name
    };
    assert_eq!(resolve("mine"), "Own mine");
    assert_eq!(resolve("MINE"), "Own mine");
    assert_eq!(resolve("quiet"), "Own quiet");
    assert_eq!(resolve("max"), "Max");
    assert_eq!(resolve("gone"), "Balanced");
    assert_eq!(resolve(""), "Balanced");
    assert_eq!(CATALOG.resolve(&CoolingConfig::default()).name, "Balanced");
}

#[test]
fn evaluate_is_linear_between_points_and_flat_outside() {
    let points = [point(30.0, 20), point(40.0, 60), point(50.0, 100)];
    let cases = [(10.0, 20), (30.0, 20), (35.0, 40), (40.0, 60), (45.0, 80), (50.0, 100), (90.0, 100)];
    let odd = [(f64::NEG_INFINITY, 20), (f64::INFINITY, 100), (f64::NAN, 100)];
    for (temperature, expected) in cases.into_iter().chain(odd) {
        assert_eq!(speed(&points, temperature), expected, "{temperature}");
        // The app draws curves while a point is dragged past its neighbour.
        assert_eq!(speed(&[points[2], points[0], points[1]], temperature), expected, "{temperature}");
    }
}

#[test]
fn evaluate_survives_bad_points() {
    assert_eq!(speed(&[], 30.0), 100);
    assert_eq!(speed(&[point(f64::NAN, 5), point(f64::INFINITY, 5)], 30.0), 100);
    assert_eq!(speed(&[point(30.0, 40)], 80.0), 40);
    assert_eq!(speed(&[point(30.0, 40), point(30.0, 60)], 30.0), 60);
    assert_eq!(speed(&[point(-0.0, 80), point(0.0, 20)], 0.0), 80);
    assert_eq!(speed(&[point(30.0, 255)], 30.0), 100);
    // From the review: the distance between these two is no number any more. It used to be 0% at every temperature between them.
    for temperature in [-1e308, 0.0, 30.0, 1e308] {
        assert_eq!(speed(&[point(-1.7e308, 0), point(1.7e308, 10)], temperature), 100);
    }
    // More than 100% is 100%, and not a steeper line up to there. The app draws with this, and the controller must agree with the picture.
    assert_eq!(speed(&[point(0.0, 0), point(60.0, 200)], 30.0), 50);
}

#[test]
fn evaluate_agrees_with_a_second_calculation() {
    let mut any = Any(3);
    for run in 0..2000 {
        let points: Vec<_> = (0..=any.below(12)).map(|_| (any.between(-20.0, 140.0).round(), any.percent())).collect();
        // What falls is raised by the rules and not here.
        let mut rising = points.clone();
        rising.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let fastest = |i: usize| rising[..=i].iter().map(|(_, percent)| *percent).max().unwrap();
        let mut rising: Vec<_> = rising.iter().enumerate().map(|(i, (t, _))| (*t, fastest(i))).collect();
        // They may come in any order.
        rising.rotate_left(any.below(points.len()));
        let curve: Vec<_> = rising.iter().map(|&(t, percent)| point(t, percent)).collect();
        for temperature in telling_temperatures(&points) {
            let (ours, expected) = (f64::from(speed(&curve, temperature)), drawn(&points, temperature));
            assert!((ours - expected).abs() <= 0.5 + 1e-9, "run {run}: {ours} instead of {expected} at {temperature} on {points:?}");
        }
    }
}
