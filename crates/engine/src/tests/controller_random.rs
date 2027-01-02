// SPDX-License-Identifier: GPL-3.0-or-later
//! The promises that must hold for any settings and any readings. One test per seed, so that they run side by side.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use nocue_core::{
    config::RuleKind,
    cooling::{Controlled, CoolingController, ProfileCatalog},
    device::{ChannelKind, CoolingChannel, MIN_PUMP_PERCENT},
    sensor::{SensorSnapshot, Values, ids},
    state::CoolingStatus,
};

use super::{Any, DEVICE, Readings, Rig, channel, controlled, cooler};
use crate::{Catalog, Controller, controller::BROKEN, rules};

pub fn channels(any: &mut Any) -> Vec<CoolingChannel> {
    if any.chance(0.5) {
        return cooler();
    }
    any.many(9, |any| {
        let index = if any.chance(0.9) { any.below(12) as u8 } else { any.next() as u8 };
        channel(index, any.one(&[ChannelKind::Pump, ChannelKind::Fan, ChannelKind::Fan]))
    })
}

fn add_tachometers(any: &mut Any, channels: &[CoolingChannel], values: &mut Values) {
    for channel in channels {
        let speed = match any.below(10) {
            0 => continue,
            1 => 0.0,
            2 => any.one(&[-1.0, 0.5, 20_001.0, 65_535.0, f64::NAN, f64::INFINITY]),
            _ => any.between(300.0, 6500.0),
        };
        values.insert(ids::fan_rpm(channel.index), speed);
    }
}

fn has_speed(channel: &CoolingChannel, values: &Values) -> bool {
    channel.kind == ChannelKind::Fan && values.get(&ids::fan_rpm(channel.index)).is_some_and(|rpm| (1.0..=20_000.0).contains(rpm))
}

fn readings(any: &mut Any, channels: &[CoolingChannel]) -> Values {
    let mut values = Values::new();
    for id in [ids::COOLANT, ids::COOLER_PROBE, ids::CPU_TEMPERATURE, ids::CPU_LOAD, ids::GPU_TEMPERATURE, ids::GPU_POWER] {
        if any.chance(if id == ids::COOLANT { 0.12 } else { 0.3 }) {
            continue;
        }
        // Mostly believable temperatures, so that the coolant is not critical all the time.
        let value = if any.chance(0.08) {
            any.temperature()
        } else if id == ids::COOLANT {
            any.between(25.0, 50.0)
        } else {
            any.between(30.0, 95.0)
        };
        values.insert(id.into(), value);
    }
    add_tachometers(any, channels, &mut values);
    values
}

/// What is known about the sensors that can stand in for others, worked out here again: what was said within the last two passes.
#[derive(Default)]
struct Known {
    recent: BTreeMap<&'static str, (f64, u32)>,
    had_coolant: bool,
}

impl Known {
    fn see(&mut self, values: &Values) {
        self.had_coolant |= is_reading(values, ids::COOLANT);
        for id in [ids::COOLANT, ids::CPU_TEMPERATURE, ids::CPU_LOAD, ids::GPU_TEMPERATURE] {
            if is_reading(values, id) {
                self.recent.insert(id, (values[id], 0));
            } else if let Some((_, age)) = self.recent.get_mut(id) {
                *age += 1;
            }
        }
        self.recent.retain(|_, (_, age)| *age <= 2);
    }

    fn get(&self, id: &str) -> Option<f64> {
        self.recent.get(id).map(|(value, _)| *value)
    }

    /// The sensor that has to take the place of this one.
    fn stand_in(&self, sensor: &str) -> Option<&'static str> {
        if self.get(ids::COOLANT).is_some() {
            return Some(ids::COOLANT);
        }
        let (measured, load) = (self.get(ids::CPU_TEMPERATURE), self.get(ids::CPU_LOAD));
        let processor = measured.or(load.map(|load| if load >= 50.0 { 90.0 } else { 45.0 + load.max(0.0) * 0.9 }));
        match (processor, self.get(ids::GPU_TEMPERATURE)) {
            (Some(processor), Some(card)) if card >= processor => Some(ids::GPU_TEMPERATURE),
            (Some(_), _) => Some(if measured.is_some() { ids::CPU_TEMPERATURE } else { ids::CPU_LOAD }),
            (None, card) => card.filter(|_| sensor.starts_with("gpu.")).map(|_| ids::GPU_TEMPERATURE),
        }
    }
}

fn is_single(channels: &[CoolingChannel], index: u8) -> bool {
    channels.iter().filter(|channel| channel.index == index).count() == 1
}

/// Whether a sensor said anything that can be true, worked out here again.
fn is_reading(values: &Values, sensor: &str) -> bool {
    let warm = ["coolant", "probe", "cpu.temperature", "gpu.temperature"].iter().any(|name| sensor.contains(name));
    values.get(sensor).is_some_and(|value| !value.is_nan() && *value != f64::NEG_INFINITY && (*value > 0.0 || !warm))
}

fn safety_rules_hold(seed: u64, has_coolant: bool) {
    let mut any = Any(seed);
    let mut controller = Controller::new();
    let (mut config, mut channels_now, mut at) = (any.cooling(), cooler(), Duration::ZERO);
    // The lowest limit that was reached, while it is critical.
    let (mut misses, mut trip) = (0, None::<f64>);
    // What must be held when the coolant reading goes missing. For channels that are new it is not worked out here.
    let (mut good, mut new_channels) = (None, false);
    let (mut normal, mut critical, mut failsafe, mut held) = (0, 0, 0, 0);
    // How often another sensor stepped in for that of a rule, and how often it was the load of the processor.
    let (mut known, mut replaced, mut by_load) = (Known::default(), 0, 0);
    let (mut regulated, mut lost_speed) = (0, 0);
    let mut absent = Vec::new();
    // For how many passes the own sensor of a rule has been missing, by its id.
    let mut gone = BTreeMap::<String, u32>::new();

    for pass in 0..25_000 {
        if any.chance(0.05) {
            config = any.cooling();
        }
        if any.chance(0.01) {
            channels_now = channels(&mut any);
            new_channels = true;
        }
        if any.chance(0.005) {
            controller.reset();
            (misses, trip, good, known) = (0, None, None, Known::default());
        }
        // Mostly a second. Sometimes late by up to a day, sometimes the same time again, once in a while as late as it gets.
        at = match any.below(1000) {
            0 => Duration::MAX,
            1..=20 => at.saturating_add(Duration::from_secs(any.below(100_000) as u64)),
            _ => at.saturating_add(Duration::from_secs(1)),
        };
        if at == Duration::MAX && any.chance(0.2) {
            at = Duration::ZERO;
        }
        let mut values = readings(&mut any, &channels_now);
        // Without coolant of its own there is often none at all, and other sensors are missing for a while too.
        if !has_coolant && pass % 100 == 0 {
            let often = [(ids::COOLANT, 0.8), (ids::CPU_TEMPERATURE, 0.6), (ids::CPU_LOAD, 0.3), (ids::GPU_TEMPERATURE, 0.3)];
            absent = often.into_iter().filter(|(_, chance)| any.chance(*chance)).map(|(id, _)| id).collect();
        }
        values.retain(|id, _| !absent.contains(&id.as_str()));
        known.see(&values);
        for id in [ids::COOLANT, ids::COOLER_PROBE, ids::CPU_TEMPERATURE, ids::CPU_LOAD, ids::GPU_TEMPERATURE, ids::GPU_POWER] {
            let missing = gone.entry(id.into()).or_default();
            *missing = if is_reading(&values, id) { 0 } else { *missing + 1 };
        }
        // What the coolant sensor said, worked out here again on its own.
        let coolant = values.get(ids::COOLANT).copied().filter(|&t| t > 0.0);
        let controlled = Controlled { has_coolant, ..controlled(&channels_now) };
        let decision = controller.decide(&config, controlled, &SensorSnapshot { at, values: values.clone() });

        let limit = if config.critical_coolant.is_finite() { config.critical_coolant.clamp(45.0, 55.0) } else { 52.0 };
        misses = if coolant.is_some() || !has_coolant { 0 } else { misses + 1 };
        // The host remembers trips on the other coolers separately.
        if !has_coolant {
            trip = None;
        }
        if coolant.is_some_and(|t| t >= limit) {
            trip = Some(trip.map_or(limit, |lowest| lowest.min(limit)));
        } else if let (Some(t), Some(lowest)) = (coolant, trip)
            && t <= lowest - 5.0
        {
            trip = None;
        }

        assert_ne!(decision.reason, BROKEN, "pass {pass}: something in the controller panicked");
        for channel in &channels_now {
            let duty = *decision.duties.get(&channel.index).unwrap_or_else(|| panic!("pass {pass}: no duty for {channel:?}"));
            assert!(duty <= 100 && (channel.kind == ChannelKind::Fan || duty >= MIN_PUMP_PERCENT), "pass {pass}: {duty} for {channel:?}");
        }
        let expected: BTreeSet<_> = channels_now.iter().map(|channel| channel.index).collect();
        assert_eq!(decision.duties.keys().copied().collect::<BTreeSet<_>>(), expected);

        let full = decision.duties.values().all(|&duty| duty == 100);
        assert!(full || trip.is_none() && misses < 3, "pass {pass}: must be at full speed with {coolant:?}, critical at {trip:?}");
        assert_eq!(decision.status == CoolingStatus::Critical, trip.is_some(), "pass {pass}: {coolant:?}, critical at {trip:?} or {limit}");
        if coolant.is_some() || !has_coolant {
            good = trip.is_none().then(|| decision.clone());
            new_channels = false;
        } else if trip.is_none() && !new_channels {
            good = good.filter(|_| misses < 3);
            assert!(good.as_ref().map_or(full, |good| *good == decision), "pass {pass}: {decision:?} instead of {good:?}");
            held += usize::from(good.is_some());
        }
        let clean = rules::cooling(config.clone());
        let profile = Catalog.resolve(&clean);
        let singles = || channels_now.iter().filter(|channel| is_single(&channels_now, channel.index));
        if misses == 0 && trip.is_none() {
            for channel in channels_now.iter().filter(|channel| profile.rule(DEVICE, channel).kind == RuleKind::Rpm) {
                let duty = decision.duties[&channel.index];
                if has_speed(channel, &values) {
                    assert!(duty >= 20, "pass {pass}: {channel:?} {decision:?}");
                    regulated += usize::from(duty < 100);
                } else {
                    assert_eq!(duty, 100, "pass {pass}: {channel:?} {decision:?}");
                    assert!(decision.reason.contains("RPM"), "pass {pass}: {channel:?} {decision:?}");
                    assert_eq!(decision.status == CoolingStatus::Failsafe, full, "pass {pass}: {decision:?}");
                    lost_speed += 1;
                }
            }
        }
        if decision.status != CoolingStatus::Normal {
            assert!(decision.follows.is_empty(), "pass {pass}: {decision:?}");
            // A missing speed has no substitute. A missing temperature may have one.
            let is_lost = |channel: &CoolingChannel| {
                let rule = profile.rule(DEVICE, channel);
                match rule.kind {
                    RuleKind::Rpm => !has_speed(channel, &values),
                    RuleKind::Curve => !is_reading(&values, &rule.sensor_id) && known.stand_in(&rule.sensor_id).is_none(),
                    RuleKind::Fixed => false,
                }
            };
            assert!(
                decision.status == CoolingStatus::Critical || misses > 0 || channels_now.iter().any(is_lost),
                "pass {pass}: {decision:?}"
            );
        } else if misses == 0 {
            for channel in singles() {
                let (rule, follows) = (profile.rule(DEVICE, channel), decision.follows.get(&channel.index));
                let stand_in = known.stand_in(&rule.sensor_id);
                match follows {
                    None if matches!(rule.kind, RuleKind::Fixed | RuleKind::Rpm) => {}
                    None => assert!(stand_in.is_none() && decision.duties[&channel.index] == 100, "pass {pass}: {channel:?} {decision:?}"),
                    Some(sensor) => {
                        assert_eq!(rule.kind, RuleKind::Curve, "pass {pass}: {channel:?} {decision:?}");
                        // Its own as long as that is there, and for two passes more.
                        if *sensor == rule.sensor_id {
                            let missing = gone.get(sensor).copied().unwrap_or(u32::MAX);
                            assert!(missing <= 2, "pass {pass}: {channel:?} follows {sensor}, which has been gone for {missing} passes");
                        } else {
                            assert!(!is_reading(&values, &rule.sensor_id), "pass {pass}: {channel:?} should follow {}", rule.sensor_id);
                            assert_eq!(Some(sensor.as_str()), stand_in, "pass {pass}: {channel:?}");
                            let air = !has_coolant
                                && !known.had_coolant
                                && rule.sensor_id == ids::COOLANT
                                && known.get(ids::CPU_TEMPERATURE).is_some();
                            assert!(air || !decision.reason.is_empty(), "pass {pass}: {channel:?} follows {sensor} without a word");
                            replaced += 1;
                            by_load += usize::from(sensor == ids::CPU_LOAD);
                        }
                    }
                }
            }
        }
        match decision.status {
            CoolingStatus::Normal => normal += 1,
            CoolingStatus::Critical => critical += 1,
            CoolingStatus::Failsafe => failsafe += 1,
            other => panic!("pass {pass}: {other:?} is not for the controller to say"),
        }
        assert!(decision.status == CoolingStatus::Normal || full && !decision.reason.is_empty(), "pass {pass}: {decision:?}");
    }
    // Proof that the test visited every state often enough to mean something.
    let visits = format!("{normal} normal, {critical} critical, {failsafe} failsafe, {held} held, {replaced} replaced, {by_load} by load");
    println!("{visits}, {regulated} regulated, {lost_speed} lost speed");
    assert!(regulated > 0 && lost_speed > 0, "{regulated} regulated, {lost_speed} lost speed");
    // Borrowed coolant is absent about 80% of the time, and no longer latches a trip.
    let enough = if has_coolant { critical > 1000 && held > 1000 } else { critical > 200 && held == 0 && by_load > 200 };
    assert!(normal > 2000 && failsafe > 30 && replaced > 1000 && enough, "{visits}");
}

fn no_fan_drops_faster_than_the_limit(seed: u64) {
    let mut any = Any(seed);
    let channels = cooler();
    for _ in 0..150 {
        let mut rig = if any.chance(0.5) { Rig::new(any.cooling()) } else { Rig::case_fans(any.cooling()) };
        let profile = Catalog.resolve(&rules::cooling(rig.config.clone()));
        let start = Readings { coolant: Some(any.between(20.0, 50.0)), cpu: Some(any.between(30.0, 90.0)), ..Default::default() };
        let mut before = rig.pass(start).duties;
        for _ in 0..100 {
            let mut maybe = |low, high| if any.chance(0.2) { None } else { Some(any.between(low, high)) };
            let readings = Readings {
                coolant: maybe(20.0, 58.0),
                cpu: maybe(30.0, 100.0),
                gpu: maybe(30.0, 90.0),
                probe: maybe(15.0, 50.0),
                load: maybe(0.0, 100.0),
            };
            let mut sample = readings.snapshot(Duration::ZERO);
            add_tachometers(&mut any, &channels, &mut sample.values);
            let decision = rig.pass_with(sample.clone());
            let after = decision.duties;
            assert!(after.iter().all(|(channel, duty)| duty + 1 >= before[channel]), "{before:?} to {after:?} with {readings:?}");
            if decision.status == CoolingStatus::Normal {
                for channel in &channels {
                    if profile.rule(DEVICE, channel).kind == RuleKind::Rpm && has_speed(channel, &sample.values) {
                        assert!(after[&channel.index] <= before[&channel.index] + 10, "{before:?} to {after:?} with {sample:?}");
                    }
                }
            }
            before = after;
        }
    }
}

macro_rules! seeds {
    ($($name:ident: $seed:expr),*) => {$(
        mod $name {
            #[test]
            fn safety_rules_hold_for_any_settings_and_any_readings() {
                super::safety_rules_hold($seed, true);
            }

            #[test]
            fn safety_rules_hold_without_a_coolant_sensor_too() {
                super::safety_rules_hold($seed + 2000, false);
            }

            #[test]
            fn without_a_change_of_settings_no_fan_ever_drops_by_more_than_the_limit() {
                super::no_fan_drops_faster_than_the_limit($seed + 1000);
            }
        }
    )*};
}

seeds!(seed_1: 1, seed_20261230: 20_261_230, seed_777: 777, seed_424242: 424_242);
