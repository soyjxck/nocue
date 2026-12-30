// SPDX-License-Identifier: GPL-3.0-or-later
//! The built-in profiles, how a profile is found by its id, and the maths that turns a curve and a temperature into a speed.
use std::{cmp::Ordering, sync::LazyLock};

use nocue_core::{
    config::{ChannelRule, CoolingConfig, CoolingProfile, CurvePoint, RuleKind},
    cooling::ProfileCatalog,
};

use crate::rules::text;

const fn at(temperature: f64, percent: u8) -> CurvePoint {
    CurvePoint::new(temperature, percent)
}

// For a 360 mm radiator and a CPU of up to 250 W. Idle coolant sits near 30 °C, a few degrees above the room.
// Each profile is at least as fast as the one before it at every temperature, and all are at full speed by 50 °C.
// In the cooler model of the simulation test, half an hour with 250 W ends at 41, 39, 37 and, for Max, 35 °C in a room of 24 °C, and at 47,
// 46, 46 and 46 °C in one of 35 °C.
const QUIET_PUMP: &[CurvePoint] = &[at(30.0, 60), at(40.0, 75), at(50.0, 100)];
const QUIET_FANS: &[CurvePoint] = &[at(30.0, 25), at(36.0, 30), at(41.0, 50), at(46.0, 80), at(50.0, 100)];
pub(crate) const BALANCED_PUMP: &[CurvePoint] = &[at(30.0, 70), at(40.0, 85), at(48.0, 100)];
pub(crate) const BALANCED_FANS: &[CurvePoint] = &[at(30.0, 30), at(35.0, 42), at(40.0, 65), at(45.0, 90), at(48.0, 100)];
const PERFORMANCE_PUMP: &[CurvePoint] = &[at(28.0, 80), at(36.0, 90), at(42.0, 100)];
const PERFORMANCE_FANS: &[CurvePoint] = &[at(28.0, 38), at(32.0, 48), at(37.0, 75), at(42.0, 100)];

static BUILT_IN: LazyLock<[CoolingProfile; 4]> = LazyLock::new(|| {
    // The default rule follows the coolant and is a fixed 100% unless told otherwise.
    let curve = |points: &[CurvePoint]| ChannelRule { kind: RuleKind::Curve, points: points.to_vec(), ..Default::default() };
    let profile = |id: &str, name: &str, pump, fans| CoolingProfile {
        id: id.into(),
        name: name.into(),
        built_in: true,
        pump,
        fans,
        ..Default::default()
    };
    [
        profile("quiet", "Quiet", curve(QUIET_PUMP), curve(QUIET_FANS)),
        profile("balanced", "Balanced", curve(BALANCED_PUMP), curve(BALANCED_FANS)),
        profile("performance", "Performance", curve(PERFORMANCE_PUMP), curve(PERFORMANCE_FANS)),
        // Exactly what it says.
        profile("max", "Max", ChannelRule::default(), ChannelRule::default()),
    ]
});

pub(crate) fn built_in() -> &'static [CoolingProfile] {
    &*BUILT_IN
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Catalog;

impl Catalog {
    pub fn new() -> Self {
        Self
    }
}

impl ProfileCatalog for Catalog {
    fn built_in(&self) -> &[CoolingProfile] {
        built_in()
    }

    fn resolve(&self, config: &CoolingConfig) -> CoolingProfile {
        active(config).clone()
    }

    fn evaluate(&self, points: &[CurvePoint], temperature: f64) -> u8 {
        speed(points, temperature)
    }
}

/// The active profile, looking at the user's first.
pub(crate) fn active(config: &CoolingConfig) -> &CoolingProfile {
    let id = &config.active_profile_id;
    find(&config.profiles, id).unwrap_or_else(|| preset(id))
}

/// The built-in profile with this id. Balanced when there is none.
pub(crate) fn preset(id: &str) -> &'static CoolingProfile {
    let [_, balanced, ..] = &*BUILT_IN;
    find(built_in(), id).unwrap_or(balanced)
}

/// The first of the profiles whose id fits best.
pub(crate) fn find<'a>(profiles: &'a [CoolingProfile], id: &str) -> Option<&'a CoolingProfile> {
    profiles.get(place(profiles, |profile| &profile.id, id)?)
}

/// The place of the first one whose id fits best.
pub(crate) fn place<T>(all: &[T], id_of: fn(&T) -> &str, id: &str) -> Option<usize> {
    let fits = |(_, one): &(usize, &T)| likeness(id_of(one), id);
    // Of several that are equal `max_by_key` takes the last.
    all.iter().enumerate().rev().max_by_key(fits).filter(|one| fits(one) > 0).map(|(place, _)| place)
}

/// How well two ids fit: 2 if they are the same, and 1 if they only differ in upper and lower case or in blanks around them, as when one
/// was typed by hand. Nothing fits an empty id.
pub(crate) fn likeness(id: &str, wanted: &str) -> u8 {
    match (key(id), key(wanted)) {
        (a, b) if a.is_empty() || a != b => 0,
        _ if id != wanted => 1,
        _ => 2,
    }
}

/// The same for all ids that count as one. Letter by letter, because `str::to_lowercase` makes two different letters of a sigma.
pub(crate) fn key(id: &str) -> String {
    text(id, usize::MAX).chars().flat_map(char::to_lowercase).collect()
}

pub(crate) fn speed(points: &[CurvePoint], temperature: f64) -> u8 {
    exact_speed(points, temperature).round() as u8
}

/// From 0 to 100. Linear between points and flat outside them. They may come in any order, because the app draws a curve while one point is
/// being dragged past another. Full speed when there is nothing to go by.
pub(crate) fn exact_speed(points: &[CurvePoint], temperature: f64) -> f64 {
    let usable = || points.iter().filter(|p| p.temperature.is_finite());
    // Of two points at one temperature the faster one counts, seen from either side.
    let below = usable().filter(|p| p.temperature <= temperature).max_by(|a, b| by_temperature(a, b).then(a.percent.cmp(&b.percent)));
    let above = usable().filter(|p| p.temperature >= temperature).min_by(|a, b| by_temperature(a, b).then(b.percent.cmp(&a.percent)));
    let (from, to) = match (below, above) {
        (Some(below), Some(above)) => (below, above),
        (Some(only), None) | (None, Some(only)) => (only, only),
        (None, None) => return 100.0,
    };
    let percent = |point: &CurvePoint| f64::from(point.percent.min(100));
    let span = to.temperature - from.temperature;
    if span == 0.0 {
        percent(from)
    } else if span.is_finite() {
        percent(from) + (percent(to) - percent(from)) * ((temperature - from.temperature) / span)
    } else {
        // So far apart that their distance is no number any more.
        100.0
    }
}

/// For temperatures that are finite numbers, and so can always be compared.
pub(crate) fn by_temperature(a: &CurvePoint, b: &CurvePoint) -> Ordering {
    a.temperature.partial_cmp(&b.temperature).unwrap_or(Ordering::Equal)
}
