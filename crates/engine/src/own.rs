// SPDX-License-Identifier: GPL-3.0-or-later
//! Rules for a cooler that follows them by itself, also when noCUE is gone. Nobody is there to help it then, so its curves are never below those
//! of the profile, and they always end at full speed.
//!
//! Some have a pump that only knows a few speeds and no curve. Each of them is safe for ever, so noCUE chooses the one that is enough right now,
//! and another one when the coolant gets warmer.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use nocue_core::{
    config::{ChannelRule, CoolingProfile, CurvePoint, RuleKind},
    cooling::{Controlled, OwnRule, OwnRules},
    device::{Abilities, ChannelKind, CoolingChannel},
    sensor::{SensorSnapshot, ids},
};

use crate::{
    catalog::{self, by_temperature},
    controller::{CRITICAL_DROP, Kept, listed, lowest, name, read},
};

/// Everything is at full speed by then, whatever the critical temperature is. Drivers refuse a curve that takes longer.
const LATEST: f64 = 60.0;

/// A channel with steps goes down by one when the lower step would be enough for coolant that is this much warmer, and has been for so long.
/// Every change can be heard. And the pump itself has a say in how warm the coolant gets, about 1 °C in the cooler model of the simulation test,
/// so with a smaller margin it could go to and fro for ever.
const MARGIN: f64 = 2.0;
const PATIENCE: Duration = Duration::from_secs(60);

pub(crate) const NO_COOLANT: &str = "This cooler does not measure its coolant, so everything runs at full speed.";

/// The onboard replacement for a rule that cannot run on the cooler.
pub(crate) fn preset_rule(preset: &CoolingProfile, kind: ChannelKind) -> &ChannelRule {
    match kind {
        ChannelKind::Pump => &preset.pump,
        ChannelKind::Fan => &preset.fans,
    }
}

/// The profile for this cooler. It has to be clean already.
pub(crate) fn rules(
    profile: &CoolingProfile,
    critical: f64,
    controlled: Controlled<'_>,
    abilities: &Abilities,
    steps: &mut Steps,
) -> OwnRules {
    let Controlled { device_id, channels, has_coolant, .. } = controlled;
    if !has_coolant {
        return full_speed(channels, NO_COOLANT);
    }
    // One that is gone may have been doing anything by the time it comes back.
    steps.channels.retain(|index, _| channels.iter().any(|channel| channel.index == *index));
    let usual = catalog::preset(&profile.id);
    let mut replaced = BTreeSet::new();
    let mut rules = BTreeMap::new();
    for channel in channels {
        let (mut rule, mut least) = (profile.rule(device_id, channel), lowest(channel.kind));
        if rule.kind == RuleKind::Rpm {
            // An onboard curve has no way to run our tachometer feedback loop.
            replaced.insert("an RPM target");
            rule = preset_rule(usual, channel.kind);
        } else if rule.kind == RuleKind::Curve && !is_own_coolant(&rule.sensor_id, device_id) {
            replaced.insert(name(&rule.sensor_id).unwrap_or("another sensor"));
            // Whatever that sensor would say, the user wants at least the lowest speed of the curve.
            least = least.max(rule.points.iter().map(|point| point.percent).min().unwrap_or(100));
            rule = preset_rule(usual, channel.kind);
        }
        let own = match abilities.steps.get(&channel.index) {
            Some(all) => steps.choose(channel.index, all, rule, least, critical),
            None => lasting(rule, least, critical, abilities.most_points),
        };
        // Two entries for one channel that do not agree: nobody can say which one is right.
        let known = rules.entry(channel.index).or_insert_with(|| own.clone());
        if *known != own {
            *known = OwnRule::Fixed(100);
        }
    }
    let reason = if replaced.is_empty() {
        String::new()
    } else {
        let replaced: Vec<_> = replaced.into_iter().collect();
        format!("This cooler can only follow its own coolant, so it uses the {} curve where you chose {}.", usual.name, listed(&replaced))
    };
    OwnRules { rules, reason }
}

pub(crate) fn full_speed(channels: &[CoolingChannel], reason: &str) -> OwnRules {
    OwnRules { rules: channels.iter().map(|channel| (channel.index, OwnRule::Fixed(100))).collect(), reason: reason.into() }
}

/// The coolant of the cooler that is controlled has a name for itself, and one with the id of the cooler in front.
fn is_own_coolant(sensor: &str, device_id: &str) -> bool {
    sensor == ids::COOLANT || sensor.strip_suffix("/coolant") == Some(device_id)
}

/// What is remembered about the channels that only know a few speeds. All other rules are the same whatever happened before.
#[derive(Debug, Default)]
pub(crate) struct Steps {
    channels: BTreeMap<u8, Step>,
    coolant: Kept,
    /// When somebody last asked.
    asked: Option<Duration>,
    /// Everything had to run at full speed for safety since then.
    was_full: bool,
}

#[derive(Debug)]
struct Step {
    /// What it was chosen for.
    rule: ChannelRule,
    least: u8,
    duty: u8,
    /// Since when a lower one would be enough.
    since: Option<Duration>,
}

impl Steps {
    /// Once for every question. `full_at`: when everything last had to run at full speed for safety. Nobody asks here in the meantime.
    pub fn look(&mut self, sensors: &SensorSnapshot, full_at: Option<Duration>) {
        self.was_full = full_at > self.asked;
        self.asked = Some(sensors.at);
        self.coolant.see(read(sensors, ids::COOLANT));
    }

    /// The next step up from the speed of the profile. Up at once, and down one after the other.
    fn choose(&mut self, channel: u8, all: &[u8], rule: &ChannelRule, least: u8, critical: f64) -> OwnRule {
        let highest = all.iter().copied().max().unwrap_or(100);
        let enough = |temperature: f64| {
            // No step can rise with the coolant if noCUE is gone by then, so the highest one comes in good time.
            if temperature >= critical - CRITICAL_DROP {
                return highest;
            }
            let speed =
                if rule.kind == RuleKind::Fixed { f64::from(rule.fixed_percent) } else { catalog::exact_speed(&rule.points, temperature) };
            let speed = speed.max(f64::from(least));
            all.iter().copied().filter(|step| f64::from(*step) >= speed).min().unwrap_or(highest)
        };
        // Without a reading for more than two passes nobody knows what is enough.
        let now = self.coolant.value.map_or(highest, enough);
        // From full speed for safety it comes down like from any other step, or a sensor that comes and goes would make it surge.
        let first = if self.was_full { highest } else { now };
        let begin = || Step { rule: rule.clone(), least, duty: first, since: None };
        let step = self.channels.entry(channel).or_insert_with(begin);
        // Somebody who has just chosen another speed wants to hear it.
        if self.was_full || step.rule != *rule || step.least != least {
            *step = begin();
        }
        if now >= step.duty {
            (step.duty, step.since) = (now, None);
        } else if self.coolant.value.is_none_or(|coolant| enough(coolant + MARGIN) >= step.duty) {
            step.since = None;
        } else {
            let at = self.asked.unwrap_or_default();
            if at.saturating_sub(*step.since.get_or_insert(at)) >= PATIENCE {
                step.duty = all.iter().copied().filter(|lower| *lower < step.duty).max().unwrap_or(highest);
                step.since = None;
            }
        }
        OwnRule::Fixed(step.duty)
    }
}

/// A rule over the coolant as a curve that is safe for ever. Even a fixed speed becomes one, because it ends at the critical temperature.
fn lasting(rule: &ChannelRule, least: u8, critical: f64, most_points: usize) -> OwnRule {
    let points = thin_out(outline(rule, least, critical.min(LATEST).floor()), most_points);
    if points.first().is_none_or(|point| point.percent >= 100) { OwnRule::Fixed(100) } else { OwnRule::Curve(points) }
}

/// The corners of the curve, at whole degrees, because these coolers know no others. Rounded down, so that it comes too early and not too late.
fn outline(rule: &ChannelRule, least: u8, full: f64) -> Vec<CurvePoint> {
    let fixed = [CurvePoint::new(0.0, rule.fixed_percent)];
    let given = if rule.kind == RuleKind::Fixed { &fixed[..] } else { &rule.points };
    // Where the curve leaves the least speed there is another corner.
    let leaves = given.windows(2).filter_map(|pair| match pair {
        [a, b] if a.percent < least && b.percent > least => {
            let part = f64::from(least.saturating_sub(a.percent)) / f64::from(b.percent.saturating_sub(a.percent));
            Some(CurvePoint::new(a.temperature + (b.temperature - a.temperature) * part, least))
        }
        _ => None,
    });
    let corners = given.iter().copied().chain(leaves).filter(|corner| corner.temperature < full);
    // The step up to full speed takes the last degree, because the cooler draws straight lines from point to point.
    let last = CurvePoint::new(full - 1.0, up(catalog::exact_speed(given, full - 1.0)));
    let mut points: Vec<_> = corners
        .chain([last])
        .map(|corner| CurvePoint::new(corner.temperature.floor(), corner.percent.max(least)))
        .chain([CurvePoint::new(full, 100)])
        .collect();
    // Of two points at one temperature the faster one stays.
    points.sort_by(|a, b| by_temperature(a, b).then(b.percent.cmp(&a.percent)));
    points.dedup_by(|next, kept| next.temperature == kept.temperature);
    points
}

/// Without the points that make no difference, and with no more than there is room for: two neighbours become one, again and again, where that
/// adds the least speed. Every step can only raise the curve. Curves of 8 to 16 points, about as people draw them, end up 0.3 points of speed
/// higher on average with room for 7. With the best choice of points there is, it would be 0.2.
fn thin_out(mut points: Vec<CurvePoint>, most: usize) -> Vec<CurvePoint> {
    while let Some((added, first, joined)) = cheapest(&points) {
        if points.len() <= most && added > 0.0 {
            break;
        }
        points.splice(first..=first.saturating_add(1), [joined]);
    }
    points
}

/// Which two neighbours become one with the least speed added: how much that is, the place of the first one, and the point that replaces them.
fn cheapest(points: &[CurvePoint]) -> Option<(f64, usize, CurvePoint)> {
    let joined = points.windows(2).enumerate().flat_map(|(first, pair)| {
        let [b, c] = pair else { return Vec::new() };
        let a = first.checked_sub(1).and_then(|before| points.get(before));
        let d = points.get(first.saturating_add(2));
        let point = |temperature: f64| {
            // The lines from here to the points on both sides have to pass over both of the old ones, and so has the point itself.
            let sides = [a.map_or(0.0, |a| line(a, b, temperature)), d.map_or(f64::from(c.percent), |d| line(c, d, temperature))];
            let percent = up(sides.into_iter().fold(line(b, c, temperature), f64::max));
            let joined = CurvePoint::new(temperature, percent);
            // The part below the first point counts from 0 °C on. So the quiet end is given up last, and a PC is there most of the time.
            let start = |next: &CurvePoint| a.copied().unwrap_or(CurvePoint::new(0.0, next.percent));
            let end = d.unwrap_or(c);
            let before = area(&start(b), b) + area(b, c) + area(c, end);
            (percent <= end.percent).then(|| (area(&start(&joined), &joined) + area(&joined, end) - before, first, joined))
        };
        (b.temperature as i32..=c.temperature as i32).map(f64::from).filter_map(point).collect()
    });
    joined.min_by(|a, b| a.0.total_cmp(&b.0))
}

/// The straight line through two points, also beyond them.
fn line(a: &CurvePoint, b: &CurvePoint, temperature: f64) -> f64 {
    let (from, to) = (f64::from(a.percent), f64::from(b.percent));
    from + (to - from) * (temperature - a.temperature) / (b.temperature - a.temperature)
}

/// Speed times degrees between two points, twice. All of these are whole numbers, so equal areas are really equal.
fn area(a: &CurvePoint, b: &CurvePoint) -> f64 {
    (f64::from(a.percent) + f64::from(b.percent)) * (b.temperature - a.temperature)
}

/// Rounds up, but not because of the last bit of a number.
fn up(percent: f64) -> u8 {
    (percent - 1e-9).ceil() as u8
}
