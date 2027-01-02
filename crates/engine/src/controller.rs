// SPDX-License-Identifier: GPL-3.0-or-later
//! Safety rules 1 to 3 of docs/ARCHITECTURE.md, and after them the active profile. One `Controller` decides for one device.
use std::{
    collections::{BTreeMap, BTreeSet},
    panic::{AssertUnwindSafe, catch_unwind},
    time::Duration,
};

use nocue_core::{
    config::{ChannelRule, CoolingConfig, CoolingProfile, RuleKind},
    cooling::{Controlled, CoolingController, CoolingDecision, OwnRules},
    device::{Abilities, ChannelKind, CoolingChannel, Duties, MIN_PUMP_PERCENT},
    sensor::{SensorSnapshot, ids},
    state::CoolingStatus,
};

use crate::{
    catalog::{self, BALANCED_FANS, BALANCED_PUMP},
    own::{self, Steps},
    rules,
};

/// How many passes the last good duty is kept when a reading is missing. The pass after that is full speed.
const PASSES_HELD: u8 = 2;

/// For so many passes after the start the sensors of the PC may have said nothing yet. The load of the processor, for example, is the
/// difference between two looks at it. Until then everything runs at full speed, but that is no failure.
const PASSES_AT_START: u8 = 10;

/// Critical ends when the coolant is this far below the critical temperature.
pub(crate) const CRITICAL_DROP: f64 = 5.0;

/// Points of duty per second. In the cooler model of the simulation test the fans keep up with a load of 250 W, and a step of one point is
/// the smallest there is. Nobody has measured what it sounds like.
const RISE: f64 = 10.0;
const FALL: f64 = 1.0;

/// A pass that comes late counts as this many seconds at most, or the fans would make up for the lost time in one jump.
const LATE: f64 = 5.0;

pub(crate) const NO_COOLANT: &str =
    "The coolant temperature cannot be read, so everything runs at full speed. If this does not stop, check the cooler's USB cable.";
pub(crate) const BROKEN: &str = "noCUE could not work out the fan speeds, so everything runs at full speed. Choose another cooling profile, or restart the PC if that does not help.";

/// Status Failsafe or Critical always means that every channel is at 100%.
#[derive(Debug)]
pub struct Controller {
    plan: Plan,
    channels: BTreeMap<u8, Channel>,
    last_pass: Option<Duration>,
    /// The last decision that was made with a coolant reading, and how many passes it has been held since then. `None` when full speed for
    /// safety has taken its place.
    good: Option<(CoolingDecision, u8)>,
    /// The lowest limit that the coolant has reached, for as long as it is critical.
    critical: Option<f64>,
    spare: Spare,
    /// For how many more passes nobody is surprised that nothing is known about the processor.
    patience: u8,
    /// When everything last had to run at full speed for safety. For `rules`, which is not asked then.
    full_at: Option<Duration>,
    /// Only for `rules`.
    steps: Steps,
    #[cfg(test)]
    pub(crate) break_down: bool,
}

impl Controller {
    pub fn new() -> Self {
        Self {
            plan: Plan::new(&CoolingConfig::default()),
            channels: BTreeMap::new(),
            last_pass: None,
            good: None,
            critical: None,
            spare: Spare::default(),
            patience: PASSES_AT_START,
            full_at: None,
            steps: Steps::default(),
            #[cfg(test)]
            break_down: false,
        }
    }

    fn pass(&mut self, config: &CoolingConfig, controlled: Controlled<'_>, sensors: &SensorSnapshot) -> CoolingDecision {
        let Controlled { device_id, channels, has_coolant, self_driving } = controlled;
        let since = match self.last_pass {
            Some(last) if sensors.at > last => sensors.at.saturating_sub(last).as_secs_f64(),
            _ => 1.0,
        };
        self.last_pass = Some(sensors.at);
        self.read_settings(config);
        // One that is gone may have been doing anything by the time it comes back.
        self.channels.retain(|index, _| channels.iter().any(|channel| channel.index == *index));
        let coolant = read(sensors, ids::COOLANT);
        self.spare.look(sensors, coolant);
        let is_early = self.patience > 0;
        self.patience = if self.spare.processor().is_some() { 0 } else { self.patience.saturating_sub(1) };
        if let Some(limit) = self.critical(coolant, has_coolant) {
            return self.full_speed(channels, CoolingStatus::Critical, too_hot(limit));
        }
        if has_coolant && coolant.is_none() {
            return self.hold(channels).unwrap_or_else(|| self.full_speed(channels, CoolingStatus::Failsafe, NO_COOLANT.into()));
        }

        let now = Now { sensors, spare: &self.spare, is_early, seconds: since.min(LATE), late: since > LATE };
        let profile = &self.plan.profile;
        let onboard = self_driving.then(|| catalog::preset(&profile.id));
        let mut lost = Lost::default();
        let duties = whole(channels.iter().map(|channel| {
            let rule = profile.rule(device_id, channel);
            // Use the same replacement as own::rules. An unused output at zero RPM must not trip a feedback loop we never run.
            let rule = match (rule.kind, onboard) {
                (RuleKind::Rpm, Some(preset)) => own::preset_rule(preset, channel.kind),
                _ => rule,
            };
            let state = self.channels.entry(channel.index).or_default();
            let duty = if rule.kind == RuleKind::Rpm {
                state.regulate(rule, channel, &now, &mut lost)
            } else {
                state.follow(rule, channel.kind, &now, &mut lost)
            };
            (channel, duty)
        }));
        let full = (lost.sensors.contains_key(&Instead::FullSpeed) || lost.speed) && duties.values().all(|&duty| duty == 100);
        let status = if full { CoolingStatus::Failsafe } else { CoolingStatus::Normal };
        let sensors = self.channels.iter().filter(|_| !full).filter_map(|(index, channel)| Some((*index, channel.follows.clone()?)));
        let follows = sensors.collect();
        let decision = CoolingDecision { duties, follows, status, reason: lost.explain() };
        self.good = Some((decision.clone(), 0));
        decision
    }

    fn read_settings(&mut self, config: &CoolingConfig) {
        #[cfg(test)]
        assert!(!self.break_down, "a test asked for this panic");
        if self.plan.given != *config {
            self.plan = Plan::new(config);
        }
    }

    /// The limit that was reached, for as long as the coolant is critical. If it was changed on the way, the lowest one counts, so raising
    /// it does not end full speed while the coolant is still hot. A missing reading cannot clear a trip on our own sensor.
    fn critical(&mut self, coolant: Option<f64>, has_coolant: bool) -> Option<f64> {
        let limit = self.plan.critical;
        if !has_coolant {
            // The hottest reading can belong to a different cooler on every pass. Only the host tracks each source and its timeout.
            self.critical = None;
            return coolant.is_some_and(|temperature| temperature >= limit).then_some(limit);
        }
        if let Some(temperature) = coolant {
            if temperature >= limit {
                self.critical = Some(self.critical.map_or(limit, |lowest| lowest.min(limit)));
            }
            self.critical = self.critical.filter(|lowest| temperature > lowest - CRITICAL_DROP);
        }
        self.critical
    }

    /// The last good decision once more, also for channels whose own sensor still works. `None` if there is none, or if it was held for
    /// long enough.
    fn hold(&mut self, channels: &[CoolingChannel]) -> Option<CoolingDecision> {
        let (good, passes) = self.good.as_mut().filter(|(_, passes)| *passes < PASSES_HELD)?;
        *passes = passes.saturating_add(1);
        let held =
            channels.iter().map(|channel| Some((channel, f64::from(*good.duties.get(&channel.index)?)))).collect::<Option<Vec<_>>>()?;
        for channel in self.channels.values_mut() {
            channel.misses = channel.misses.saturating_add(1);
        }
        Some(CoolingDecision { duties: whole(held), ..good.clone() })
    }

    fn full_speed(&mut self, channels: &[CoolingChannel], status: CoolingStatus, reason: String) -> CoolingDecision {
        self.good = None;
        self.full_at = self.last_pass;
        for channel in channels {
            self.channels.entry(channel.index).or_default().full_speed();
        }
        let duties = channels.iter().map(|channel| (channel.index, 100)).collect();
        CoolingDecision { duties, follows: BTreeMap::new(), status, reason }
    }
}

impl Default for Controller {
    fn default() -> Self {
        Self::new()
    }
}

impl CoolingController for Controller {
    fn decide(&mut self, config: &CoolingConfig, controlled: Controlled<'_>, sensors: &SensorSnapshot) -> CoolingDecision {
        // Nothing in here is known to panic. If something does all the same, the cooling loop must not notice more than full speed. What the
        // panic may have left half done is thrown away, so nobody has to think about unwinding.
        catch_unwind(AssertUnwindSafe(|| self.pass(config, controlled, sensors))).unwrap_or_else(|_| {
            self.channels.clear();
            self.full_speed(controlled.channels, CoolingStatus::Failsafe, BROKEN.into())
        })
    }

    fn rules(&mut self, config: &CoolingConfig, controlled: Controlled<'_>, sensors: &SensorSnapshot, abilities: &Abilities) -> OwnRules {
        // Nothing that `decide` remembers is touched here.
        catch_unwind(AssertUnwindSafe(|| {
            self.read_settings(config);
            self.steps.look(sensors, self.full_at);
            own::rules(&self.plan.profile, self.plan.critical, controlled, abilities, &mut self.steps)
        }))
        .unwrap_or_else(|_| {
            self.steps = Steps::default();
            own::full_speed(controlled.channels, BROKEN)
        })
    }

    fn reset(&mut self) {
        self.channels.clear();
        self.last_pass = None;
        self.good = None;
        self.critical = None;
        self.spare = Spare::default();
        self.patience = PASSES_AT_START;
        self.full_at = None;
        self.steps = Steps::default();
    }
}

/// The settings as they were given last, and what they come down to. They are cleaned here once more, so cooling is safe even if the caller
/// forgot, and only when they change. A NaN in them never equals itself, so such settings are cleaned on every pass, which costs little.
#[derive(Debug)]
struct Plan {
    given: CoolingConfig,
    profile: CoolingProfile,
    critical: f64,
}

impl Plan {
    fn new(given: &CoolingConfig) -> Self {
        let clean = rules::cooling(given.clone());
        Self { given: given.clone(), profile: catalog::active(&clean).clone(), critical: clean.critical_coolant }
    }
}

/// What one pass has to go by.
struct Now<'a> {
    sensors: &'a SensorSnapshot,
    spare: &'a Spare,
    is_early: bool,
    seconds: f64,
    /// So much time has passed since the last one that what was remembered about temperatures says nothing any more.
    late: bool,
}

/// The readings that can take the place of a sensor that is not there.
#[derive(Debug, Default)]
struct Spare {
    coolant: Kept,
    had_coolant: bool,
    cpu: Kept,
    load: Kept,
    gpu: Kept,
}

impl Spare {
    fn look(&mut self, sensors: &SensorSnapshot, coolant: Option<f64>) {
        self.had_coolant |= coolant.is_some();
        self.coolant.see(coolant);
        self.cpu.see(read(sensors, ids::CPU_TEMPERATURE));
        self.load.see(read(sensors, ids::CPU_LOAD));
        self.gpu.see(read(sensors, ids::GPU_TEMPERATURE));
    }

    /// Its temperature, or what that most likely is at its load.
    fn processor(&self) -> Option<StandIn> {
        let measured = |temperature| StandIn { instead: Instead::Chips, sensor: ids::CPU_TEMPERATURE, temperature };
        let guessed = |load| StandIn { instead: Instead::Load, sensor: ids::CPU_LOAD, temperature: by_load(load) };
        self.cpu.value.map(measured).or_else(|| self.load.value.map(guessed))
    }

    /// The best there is when a rule asks for this sensor and it is not there: the coolant, and without any the hotter one of processor and
    /// graphics card. `None` means full speed.
    fn stand_in(&self, sensor: &str) -> Option<StandIn> {
        if let Some(temperature) = self.coolant.value {
            return Some(StandIn { instead: Instead::Coolant, sensor: ids::COOLANT, temperature });
        }
        let card = self.gpu.value.map(|temperature| StandIn { instead: Instead::Graphics, sensor: ids::GPU_TEMPERATURE, temperature });
        let Some(processor) = self.processor() else {
            // A cool graphics card says nothing about the processor. It is only enough for whoever goes by the graphics card anyway.
            return card.filter(|_| sensor.starts_with("gpu."));
        };
        // The other way round the processor is enough: a graphics card has fans of its own, and many PCs have none that can be read.
        Some(match card {
            Some(card) if card.temperature >= processor.temperature => StandIn { instead: processor.instead, ..card },
            _ => processor,
        })
    }
}

/// A reading that goes on counting when it is missing for two passes, just like the one that a rule asks for.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    pub value: Option<f64>,
    misses: u8,
}

impl Kept {
    pub fn see(&mut self, reading: Option<f64>) {
        self.misses = if reading.is_some() { 0 } else { self.misses.saturating_add(1) };
        if self.misses == 0 || self.misses > PASSES_HELD {
            self.value = reading;
        }
    }
}

struct StandIn {
    instead: Instead,
    /// The one that decides.
    sensor: &'static str,
    temperature: f64,
}

/// What is used in place of a sensor that is not there, in the order in which the user reads about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Instead {
    Coolant,
    /// The hotter one of processor and graphics card.
    Chips,
    /// The same, but nobody knows the temperature of the processor.
    Load,
    /// The graphics card alone.
    Graphics,
    FullSpeed,
}

/// How warm the processor most likely is: 45 °C without any load, and 90 °C from 50% on. With two threads per core that means that every
/// core is busy, and then the processor already draws nearly all of the power that it ever will.
fn by_load(percent: f64) -> f64 {
    45.0 + 45.0 * (percent / 50.0).clamp(0.0, 1.0)
}

/// How warm the coolant would be with a chip at this temperature. The coolant curves become curves that suit air by it, and Quiet is still
/// quieter than Balanced: a chip of 45 °C is idle like coolant of 30 °C, and one of 90 °C as hot as coolant of 48 °C.
fn as_coolant(chip: f64) -> f64 {
    30.0 + (chip - 45.0) * 0.4
}

/// What is remembered about one channel between passes.
#[derive(Debug, Default)]
struct Channel {
    /// Before rounding. `None` until there has been a pass.
    duty: Option<f64>,
    /// The rule behind the duty. `None` at first, and when it is full speed for safety.
    rule: Option<ChannelRule>,
    /// The sensor behind the duty, which is not always the one of the rule. `None` for a fixed speed.
    follows: Option<String>,
    /// Passes in a row without a reading.
    misses: u8,
    adjusted_at: Option<Duration>,
    rpm_key: Option<String>,
    rpm_floor: u8,
    steady: Steady,
}

impl Channel {
    /// Use each fan's own tachometer, including when several fans share a target. Start at full power and
    /// wait for the fan to settle between corrections. Never reduce power on missing or invalid feedback.
    fn regulate(&mut self, rule: &ChannelRule, channel: &CoolingChannel, now: &Now<'_>, lost: &mut Lost) -> f64 {
        if self.rule.as_ref().is_none_or(|last| last.kind != RuleKind::Rpm) || self.rpm_key.as_ref() != Some(&channel.key) {
            *self = Self {
                duty: Some(100.0),
                rule: Some(rule.clone()),
                adjusted_at: Some(now.sensors.at),
                rpm_key: Some(channel.key.clone()),
                rpm_floor: 20,
                ..Self::default()
            };
        }
        let tach = now.sensors.get(&ids::fan_rpm(channel.index));
        let measured = tach.filter(|v| (1.0..=20_000.0).contains(v));
        let target = rule.target_rpm.filter(|_| channel.kind == ChannelKind::Fan);
        let Some((rpm, target)) = measured.zip(target) else {
            // Don't hunt around a stall point on the next descent. A missing sample isn't proof of a stall.
            if tach == Some(0.0)
                && let Some(duty) = self.duty.filter(|d| *d < 100.0)
            {
                self.rpm_floor = self.rpm_floor.max((duty as u8).saturating_add(10).min(100));
            }
            self.duty = Some(100.0);
            self.adjusted_at = Some(now.sensors.at);
            lost.speed = true;
            return 100.0;
        };
        if now.late {
            self.duty = Some(100.0);
        }
        // A short gap in coolant readings held this duty. Give the fan time to settle before adjusting it again.
        if now.late || self.misses > 0 {
            self.adjusted_at = Some(now.sensors.at);
            self.misses = 0;
        }
        let duty = self.duty.unwrap_or(100.0);
        if self.adjusted_at.is_some_and(|at| now.sensors.at.saturating_sub(at) < Duration::from_secs(1)) {
            return duty;
        }
        let target = f64::from(target);
        let error = target - rpm;
        let correction = if error.abs() <= (target * 0.02).max(20.0) {
            0.0
        } else {
            // Half of the proportional correction, rounded so small persistent errors still move a PWM step.
            error.signum() * (0.5 * duty * error.abs() / rpm).round().max(1.0)
        };
        let duty = (duty + correction.clamp(-FALL, RISE)).clamp(f64::from(self.rpm_floor), 100.0);
        self.duty = Some(duty);
        self.adjusted_at = Some(now.sensors.at);
        duty
    }

    fn follow(&mut self, rule: &ChannelRule, kind: ChannelKind, now: &Now<'_>, lost: &mut Lost) -> f64 {
        let changed = self.rule.as_ref().is_some_and(|known| known != rule);
        if changed || now.late {
            // The average from before would say how warm it was the last time somebody looked.
            self.steady = Steady::default();
        }
        let target = if rule.kind == RuleKind::Fixed {
            self.follows = None;
            rule.fixed_percent
        } else if let Some(reading) = read(now.sensors, &rule.sensor_id) {
            self.misses = 0;
            self.follows = Some(rule.sensor_id.clone());
            catalog::speed(&rule.points, self.steady.settle(&rule.sensor_id, reading, now.seconds))
        } else {
            self.misses = self.misses.saturating_add(1);
            // Only what this very rule has given is held.
            if let Some(duty) = self.duty.filter(|_| self.rule.as_ref() == Some(rule) && self.misses <= PASSES_HELD) {
                return duty;
            }
            // There is nothing to wait for any more, also if there was nothing to hold.
            self.misses = self.misses.max(PASSES_HELD + 1);
            let Some(stand_in) = now.spare.stand_in(&rule.sensor_id) else {
                self.follows = None;
                // Not a word about it at the start, and it is not remembered either, or it would take a minute to come down again.
                if !now.is_early {
                    lost.note(&rule.sensor_id, Instead::FullSpeed);
                    self.full_speed();
                }
                return 100.0;
            };
            // Measured chip temperatures are normal for an air-cooled PC. Still warn if a known or explicitly named cooler disappears.
            let air = rule.sensor_id == ids::COOLANT && !now.spare.had_coolant && stand_in.instead == Instead::Chips;
            if stand_in.sensor != rule.sensor_id && !air {
                lost.note(&rule.sensor_id, stand_in.instead);
            }
            self.replace(rule, kind, &stand_in, now.seconds)
        };
        // Someone who picks another profile or drags a curve expects to hear it at once. Only temperature changes are smoothed.
        let target = f64::from(target);
        let duty = match self.duty {
            Some(duty) if !changed && target > duty => target.min(duty + RISE * now.seconds),
            Some(duty) if !changed => target.max(duty - FALL * now.seconds),
            _ => target,
        };
        self.duty = Some(duty);
        if changed || self.rule.is_none() {
            self.rule = Some(rule.clone());
        }
        duty
    }

    /// The speed for a rule whose sensor is missing.
    fn replace(&mut self, rule: &ChannelRule, kind: ChannelKind, stand_in: &StandIn, seconds: f64) -> u8 {
        self.follows = Some(stand_in.sensor.into());
        let coolant = if stand_in.instead == Instead::Coolant {
            self.steady.settle(ids::COOLANT, stand_in.temperature, seconds)
        } else {
            // One average for both chips, or it would start again whenever the other one is the hotter one.
            as_coolant(self.steady.settle("the hotter chip", stand_in.temperature, seconds))
        };
        let points = match kind {
            // A curve over coolant is still the user's own.
            _ if part(&rule.sensor_id) == Part::Coolant => &rule.points,
            ChannelKind::Pump => BALANCED_PUMP,
            ChannelKind::Fan => BALANCED_FANS,
        };
        // Whatever the missing sensor would say, the user wants at least the lowest speed of the curve.
        let lowest = rule.points.iter().map(|point| point.percent).min().unwrap_or(100);
        catalog::speed(points, coolant).max(lowest)
    }

    /// From here the fans come down as slowly as after a real load, so a sensor that comes and goes does not make them surge. The rule and
    /// the temperatures from before have no say in what follows.
    fn full_speed(&mut self) {
        *self = Self { duty: Some(100.0), ..Self::default() };
    }
}

/// Turns a reading that wobbles into a temperature that does not make the fans wobble. The default remembers nothing.
#[derive(Debug, Default)]
struct Steady {
    sensor: String,
    average: f64,
    held: f64,
    /// The highest average since it went below the one held, and for how many seconds it has been there.
    highest: f64,
    below: f64,
}

impl Steady {
    /// The temperature to look up on the curve. It follows every rise, but comes down only after a real drop, or once a small one has lasted
    /// for half a minute. So the fans still end up on the curve.
    fn settle(&mut self, sensor: &str, reading: f64, seconds: f64) -> f64 {
        if self.sensor != sensor {
            *self = Self { sensor: sensor.into(), average: reading, held: reading, highest: reading, below: 0.0 };
        }
        // A chip can jump 30 degrees and back within two seconds, and its load even more. Liquid cannot, so it needs no averaging.
        let liquid = matches!(part(sensor), Part::Coolant | Part::Probe);
        self.average = if liquid {
            reading
        } else {
            let time = if reading > self.average { 6.0 } else { 20.0 };
            self.average + (reading - self.average) * (1.0 - (-seconds / time).exp())
        };
        let small = if liquid { 0.5 } else { 5.0 };
        if self.average >= self.held || self.average < self.held - small {
            self.held = self.average;
            self.below = 0.0;
        } else {
            self.highest = if self.below == 0.0 { self.average } else { self.highest.max(self.average) };
            self.below += seconds;
            if self.below >= 30.0 {
                self.held = self.highest;
                self.below = 0.0;
            }
        }
        self.held
    }
}

/// The sensors that rules asked for and that were not there, by what is used instead.
#[derive(Debug, Default)]
struct Lost {
    sensors: BTreeMap<Instead, Missing>,
    speed: bool,
}

#[derive(Debug, Default)]
struct Missing {
    coolant: bool,
    /// All others.
    names: BTreeSet<&'static str>,
}

impl Lost {
    fn note(&mut self, sensor: &str, instead: Instead) {
        let missing = self.sensors.entry(instead).or_default();
        if part(sensor) == Part::Coolant {
            missing.coolant = true;
        } else {
            missing.names.insert(name(sensor).unwrap_or("a sensor of a cooling curve"));
            // That is why its load is used.
            missing.names.extend((instead == Instead::Load).then_some(CPU));
        }
    }

    /// The same text from pass to pass, so the log gets one line per event. Empty when nothing is missing.
    fn explain(&self) -> String {
        let mut sentences = Vec::new();
        if self.speed {
            sentences.push("An RPM target needs a fan with a valid speed reading. Affected channels run at full speed.".into());
        }
        for (instead, missing) in &self.sensors {
            let so = match instead {
                Instead::Coolant => "so the coolant is used instead, with the Balanced curve.",
                Instead::Chips => "so the hotter of CPU and GPU is used instead, with a curve for air.",
                Instead::Load => "so the CPU load is used instead, or the GPU if that is hotter, with a curve for air.",
                Instead::Graphics => "so the GPU temperature is used instead, with a curve for air.",
                Instead::FullSpeed => {
                    "and nothing else says how hot the CPU is, so what follows it runs at full speed. Choose another sensor for that curve."
                }
            };
            if missing.coolant {
                sentences.push(match instead {
                    Instead::Coolant => {
                        "The coolant temperature of a curve cannot be read, so that of another cooler is used instead.".into()
                    }
                    Instead::Load => format!("There is no coolant temperature, and {CPU} cannot be read, {so}"),
                    _ => format!("There is no coolant temperature, {so}"),
                });
            }
            if !missing.names.is_empty() {
                let all = listed(&missing.names.iter().copied().collect::<Vec<_>>());
                let mut letters = all.chars();
                let first = letters.next().into_iter().flat_map(char::to_uppercase);
                sentences.push(format!("{}{} cannot be read, {so}", first.collect::<String>(), letters.as_str()));
            }
        }
        sentences.join(" ")
    }
}

const CPU: &str = "the CPU temperature";

/// What a sensor belongs to, as far as that matters here.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Coolant,
    Probe,
    Other,
}

/// Every sensor of a cooler also has a name with the id of its device in front, for example "commander-core:SERIAL/coolant".
fn part(sensor: &str) -> Part {
    let name = sensor.rsplit_once('/').map(|(_, name)| name).or_else(|| sensor.strip_prefix("cooler."));
    match name {
        Some("coolant") => Part::Coolant,
        Some(name) if name.starts_with("probe") => Part::Probe,
        _ => Part::Other,
    }
}

/// How a sensor is called within a sentence. `None` if nobody would know which one is meant.
pub(crate) fn name(sensor: &str) -> Option<&'static str> {
    Some(match sensor {
        ids::CPU_TEMPERATURE => CPU,
        ids::CPU_GPU_TEMPERATURE => "the combined CPU and GPU temperature",
        ids::CPU_LOAD => "the CPU load",
        ids::CPU_POWER => "the CPU power",
        ids::GPU_TEMPERATURE => "the GPU temperature",
        ids::GPU_HOTSPOT => "the GPU hot spot",
        ids::GPU_MEMORY_TEMPERATURE => "the GPU memory temperature",
        ids::GPU_LOAD => "the GPU load",
        ids::GPU_POWER => "the GPU power",
        ids::MEMORY_LOAD => "the memory load",
        _ => match part(sensor) {
            Part::Coolant => "the coolant of another cooler",
            Part::Probe => "the probe",
            Part::Other => return None,
        },
    })
}

/// "a", "a and b" or "a, b and c".
pub(crate) fn listed(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, others)) if !others.is_empty() => format!("{} and {last}", others.join(", ")),
        _ => names.concat(),
    }
}

/// The slowest that a channel may ever run.
pub(crate) fn lowest(kind: ChannelKind) -> u8 {
    if kind == ChannelKind::Pump { MIN_PUMP_PERCENT } else { 0 }
}

fn too_hot(limit: f64) -> String {
    let tenths = |temperature: f64| (temperature * 10.0).round() / 10.0;
    format!(
        "The coolant reached {} °C, so everything runs at full speed until it is down to {} °C. Check that the pump and all fans are turning.",
        tenths(limit),
        tenths(limit - CRITICAL_DROP)
    )
}

/// `None` for a reading that cannot be used. The limits keep absurd numbers from turning into NaN further on, and an endless coolant
/// temperature still counts as too hot.
pub(crate) fn read(sensors: &SensorSnapshot, id: &str) -> Option<f64> {
    let value = sensors.get(id).filter(|value| !value.is_nan() && *value != f64::NEG_INFINITY)?;
    // In a running PC a temperature never gets down to zero. A sensor that says so has failed.
    let failed = value <= 0.0 && (part(id) != Part::Other || id.ends_with("temperature") || id.ends_with("hotspot"));
    (!failed).then_some(value.clamp(-1e6, 1e6))
}

/// Whole numbers for all channels. Every decision that is not full speed goes through here, so rule 1 holds whatever a profile says.
fn whole<'a>(all: impl IntoIterator<Item = (&'a CoolingChannel, f64)>) -> Duties {
    let mut duties = Duties::new();
    for (channel, duty) in all {
        let duty = (duty.round() as u8).clamp(lowest(channel.kind), 100);
        // Two entries for one channel: the faster one counts.
        duties.entry(channel.index).and_modify(|other| *other = duty.max(*other)).or_insert(duty);
    }
    duties
}
