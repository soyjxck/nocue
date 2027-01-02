// SPDX-License-Identifier: GPL-3.0-or-later
//! A pump, six fans and a clock that moves one second per pass, and random input of the kind nobody should ever send.
mod catalog;
mod controller;
mod controller_random;
mod effects;
mod effects_each;
mod importer;
mod own;
mod rules;
mod rules_random;
mod simulation;
mod speed;

use std::{collections::BTreeMap, time::Duration};

use nocue_core::{
    color::Rgb,
    config::{
        ChannelRule, CoolingConfig, CoolingProfile, CurvePoint, DeviceConfig, EffectKind, EffectSettings, FanGroup, GeneralConfig,
        LightingConfig, NoCueConfig, RuleKind, ScreenConfig, ScreenFace, Slide,
    },
    cooling::{Controlled, CoolingController, CoolingDecision},
    device::{ChannelKind, CoolingChannel},
    option::OptionValue,
    scene::{Chosen, Cue, Scene},
    screen::{Design, Element, ElementKind},
    sensor::{SensorSnapshot, Values, ids},
};

use crate::Controller;

pub fn channel(index: u8, kind: ChannelKind) -> CoolingChannel {
    CoolingChannel { index, key: index.to_string(), kind, name: format!("Channel {index}"), tells_duty: true }
}

pub fn cooler() -> Vec<CoolingChannel> {
    (0..=6).map(|index| channel(index, if index == 0 { ChannelKind::Pump } else { ChannelKind::Fan })).collect()
}

/// What the sensors say in one pass. `NOTHING` is a pass without any reading.
#[derive(Clone, Copy, Debug, Default)]
pub struct Readings {
    pub coolant: Option<f64>,
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    pub probe: Option<f64>,
    /// Of the processor, in percent.
    pub load: Option<f64>,
}

pub const NOTHING: Readings = Readings { coolant: None, cpu: None, gpu: None, probe: None, load: None };

pub fn coolant(temperature: f64) -> Readings {
    Readings { coolant: Some(temperature), ..NOTHING }
}

/// Without coolant.
pub fn chips(cpu: f64, gpu: f64) -> Readings {
    Readings { cpu: Some(cpu), gpu: Some(gpu), ..NOTHING }
}

impl Readings {
    /// With one more sensor, for example a load.
    pub fn and(self, sensor: &str, value: f64) -> SensorSnapshot {
        let mut snapshot = self.snapshot(Duration::ZERO);
        snapshot.values.insert(sensor.into(), value);
        snapshot
    }

    pub fn cpu(self, temperature: f64) -> Self {
        Self { cpu: Some(temperature), ..self }
    }

    pub fn probe(self, temperature: f64) -> Self {
        Self { probe: Some(temperature), ..self }
    }

    pub fn values(self) -> Values {
        [
            (ids::COOLANT, self.coolant),
            (ids::CPU_TEMPERATURE, self.cpu),
            (ids::GPU_TEMPERATURE, self.gpu),
            (ids::COOLER_PROBE, self.probe),
            (ids::CPU_LOAD, self.load),
        ]
        .into_iter()
        .filter_map(|(id, value)| Some((id.to_owned(), value?)))
        .collect()
    }

    pub fn snapshot(self, at: Duration) -> SensorSnapshot {
        SensorSnapshot { at, values: self.values() }
    }
}

pub const DEVICE: &str = "cooler:TEST";

/// The cooler of these tests, or one with other channels.
pub fn controlled(channels: &[CoolingChannel]) -> Controlled<'_> {
    Controlled { device_id: DEVICE, channels, has_coolant: true, self_driving: false }
}

pub struct Rig {
    pub controller: Controller,
    pub config: CoolingConfig,
    pub now: Duration,
    pub has_coolant: bool,
}

impl Rig {
    pub fn new(config: CoolingConfig) -> Self {
        Self { controller: Controller::new(), config, now: Duration::from_secs(100), has_coolant: true }
    }

    /// The same channels, but nothing that could measure coolant.
    pub fn case_fans(config: CoolingConfig) -> Self {
        Self { has_coolant: false, ..Self::new(config) }
    }

    pub fn profile(id: &str) -> Self {
        Self::new(CoolingConfig { active_profile_id: id.into(), ..Default::default() })
    }

    pub fn pass(&mut self, readings: Readings) -> CoolingDecision {
        self.pass_with(readings.snapshot(Duration::ZERO))
    }

    /// For readings that `Readings` has no name for. Their time does not matter.
    pub fn pass_with(&mut self, readings: SensorSnapshot) -> CoolingDecision {
        self.now += Duration::from_secs(1);
        let channels = cooler();
        let controlled = Controlled { has_coolant: self.has_coolant, ..controlled(&channels) };
        self.controller.decide(&self.config, controlled, &SensorSnapshot { at: self.now, ..readings })
    }

    pub fn fan_with(&mut self, readings: SensorSnapshot) -> u8 {
        self.pass_with(readings).duties[&1]
    }

    /// The duty of the first fan, which the others share unless a test says otherwise.
    pub fn fan(&mut self, readings: Readings) -> u8 {
        self.pass(readings).duties[&1]
    }

    pub fn passes(&mut self, count: usize, readings: Readings) -> CoolingDecision {
        (1..count).for_each(|_| drop(self.pass(readings)));
        self.pass(readings)
    }
}

/// Settings whose only profile is this one, already active.
pub fn with(fans: ChannelRule, pump: ChannelRule, own: &[(u8, ChannelRule)]) -> CoolingConfig {
    let overrides = own.iter().map(|(channel, rule)| (channel.to_string(), rule.clone())).collect();
    let profile = CoolingProfile { id: "test".into(), name: "Test".into(), fans, pump, overrides, ..Default::default() };
    CoolingConfig { active_profile_id: "test".into(), profiles: vec![profile], ..Default::default() }
}

pub fn with_fans(fans: ChannelRule) -> CoolingConfig {
    with(fans, ChannelRule::default(), &[])
}

pub fn fixed(percent: u8) -> ChannelRule {
    ChannelRule { fixed_percent: percent, ..Default::default() }
}

pub fn curve(sensor: &str, points: &[(f64, u8)]) -> ChannelRule {
    let points = points.iter().map(|&(temperature, percent)| CurvePoint::new(temperature, percent)).collect();
    ChannelRule { kind: RuleKind::Curve, sensor_id: sensor.into(), points, ..Default::default() }
}

/// The speed that a curve means at a temperature, worked out here a second time and in another way than in the catalogue: straight lines
/// from point to point, flat outside, never falling, and the faster of two points at one temperature.
pub fn drawn(points: &[(f64, u8)], temperature: f64) -> f64 {
    let speed_at = |t: f64| points.iter().filter(|p| p.0 <= t).map(|p| f64::from(p.1.min(100))).fold(0.0, f64::max);
    let before = points.iter().map(|p| p.0).filter(|t| *t <= temperature).fold(f64::NEG_INFINITY, f64::max);
    let after = points.iter().map(|p| p.0).filter(|t| *t > temperature).fold(f64::INFINITY, f64::min);
    match (before.is_finite(), after.is_finite()) {
        (true, true) => speed_at(after) - (speed_at(after) - speed_at(before)) * (after - temperature) / (after - before),
        (true, false) => speed_at(before),
        _ => speed_at(after),
    }
}

/// Every point of a curve, halfway between them, and every half degree. This is where a mistake in the maths shows.
pub fn telling_temperatures(points: &[(f64, u8)]) -> Vec<f64> {
    let mut all: Vec<_> = points.iter().map(|(t, _)| *t).filter(|t| (0.0..=120.0).contains(t)).collect();
    all.sort_by(f64::total_cmp);
    let halfway: Vec<_> = all.windows(2).map(|pair| f64::midpoint(pair[0], pair[1])).collect();
    all.into_iter().chain(halfway).chain((0..=240).map(|half| f64::from(half) / 2.0)).collect()
}

#[track_caller]
pub fn assert_all(percent: u8, decision: &CoolingDecision) {
    assert_eq!(decision.duties, cooler().iter().map(|channel| (channel.index, percent)).collect(), "{decision:?}");
}

/// Random numbers from a fixed seed (SplitMix64), and random settings made of them: endless numbers, clashing ids, far too much of
/// everything.
pub struct Any(pub u64);

impl Any {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let x = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }

    /// From 0 up to 1.
    pub fn part(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    pub fn between(&mut self, low: f64, high: f64) -> f64 {
        low + self.part() * (high - low)
    }

    /// From 0 up to, but not including, `end`.
    pub fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    pub fn chance(&mut self, chance: f64) -> bool {
        self.part() < chance
    }

    pub fn one<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())].clone()
    }

    pub fn many<T>(&mut self, most: usize, mut make: impl FnMut(&mut Self) -> T) -> Vec<T> {
        let count = if self.chance(0.02) { most * 6 } else { self.below(most) };
        (0..count).map(|_| make(self)).collect()
    }

    pub fn temperature(&mut self) -> f64 {
        const ODD: [f64; 9] = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX, f64::MIN, f64::MIN_POSITIVE, 0.0, -0.0, -1.0];
        if self.chance(0.15) { self.one(&ODD) } else { (self.between(5.0, 95.0) * 10.0).round() / 10.0 }
    }

    pub fn percent(&mut self) -> u8 {
        if self.chance(0.1) { self.one(&[0, 101, 128, 255]) } else { self.below(101) as u8 }
    }

    pub fn id(&mut self) -> String {
        // Many bytes for each letter, because the limits count letters.
        let long = "\u{591C}".repeat(300);
        self.one(&["", "", " ", "mine", "Mine", "mine", "quiet", "BALANCED", "max", "a\0b", "\u{feff}", "x/y", &long, "e\u{301}\u{1F600}"])
            .into()
    }

    pub fn sensor(&mut self) -> String {
        let long = "\u{591C}".repeat(500);
        let ids = [
            "",
            ids::COOLANT,
            ids::COOLANT,
            ids::COOLANT,
            ids::COOLER_PROBE,
            ids::CPU_TEMPERATURE,
            ids::CPU_LOAD,
            ids::GPU_TEMPERATURE,
            ids::GPU_POWER,
            "cpu.",
            "gone",
            &long,
        ];
        self.one(&ids).into()
    }

    pub fn color(&mut self) -> Rgb {
        let [r, g, b, ..] = self.next().to_le_bytes();
        Rgb::new(r, g, b)
    }

    pub fn rule(&mut self) -> ChannelRule {
        let (kind, target_rpm) = match self.below(10) {
            0 | 1 => (RuleKind::Fixed, None),
            2 => (RuleKind::Rpm, self.one(&[None, Some(0), Some(299), Some(300), Some(6000), Some(6001), Some(u16::MAX)])),
            3 | 4 => (RuleKind::Rpm, Some(300 + self.below(5701) as u16)),
            _ => (RuleKind::Curve, None),
        };
        ChannelRule {
            kind,
            fixed_percent: self.percent(),
            target_rpm,
            sensor_id: self.sensor(),
            points: self.many(9, |any| CurvePoint::new(any.temperature(), any.percent())),
        }
    }

    pub fn profile(&mut self) -> CoolingProfile {
        CoolingProfile {
            id: self.id(),
            name: self.id(),
            built_in: self.chance(0.2),
            pump: self.rule(),
            fans: self.rule(),
            overrides: self.many(5, |any| (any.channel_key(), any.rule())).into_iter().collect(),
            groups: self.many(3, |any| (any.id(), any.rule())).into_iter().collect(),
            of_groups: BTreeMap::new(),
        }
    }

    pub fn group(&mut self) -> FanGroup {
        FanGroup { id: self.id(), name: self.id(), radiator_of: self.chance(0.5).then(|| self.id()), fans: self.many(6, Self::channel_key) }
    }

    /// Mostly of the device in these tests, and some that nobody should ever write.
    pub fn channel_key(&mut self) -> String {
        let index = self.below(40);
        match self.below(12) {
            0..5 => index.to_string(),
            5..8 => format!("{DEVICE}/{index}"),
            8 => DEVICE.into(),
            9 => self.one(&["other:DEVICE/3", "other:DEVICE/SERIAL"]).into(),
            _ => self.one(&["", "/", "/3", "a/b/3", "a/", "007", "+1", "-1", "256", "1.0", "a\0b/1", " x/2", "other:DEVICE"]).into(),
        }
    }

    pub fn device(&mut self) -> DeviceConfig {
        let value = |any: &mut Self| match any.below(4) {
            0 => OptionValue::Switch(any.chance(0.5)),
            1 => OptionValue::Choice(any.id()),
            2 => OptionValue::Number(any.next() as i32),
            _ => OptionValue::Color(any.color()),
        };
        DeviceConfig {
            name: self.chance(0.5).then(|| self.id()),
            parts: self.many(6, |any| (any.id(), any.id())).into_iter().collect(),
            control: self.one(&[None, Some(false), Some(true)]),
            options: self.many(6, |any| (any.id(), value(any))).into_iter().collect(),
        }
    }

    pub fn screen(&mut self) -> ScreenConfig {
        let media = [
            None,
            Some(""),
            Some("0123456789abcdef0123456789abcdef"),
            Some("..\\..\\secret"),
            Some("/etc/passwd"),
            Some("a:b"),
            Some(".hidden"),
            Some("ok-1_2.gif"),
        ];
        ScreenConfig {
            enabled: self.chance(0.9),
            brightness: self.percent(),
            rotation: if self.chance(0.5) { self.below(16) as u16 * 45 } else { self.next() as u16 },
            face: self.one(&[ScreenFace::Gauge, ScreenFace::Dual, ScreenFace::Clock, ScreenFace::Image]),
            primary_sensor_id: self.sensor(),
            secondary_sensor_id: self.sensor(),
            accent: self.color(),
            media_id: self.one(&media).map(Into::into),
            overlay: self.many(6, Self::element),
            design: Design { name: self.words(), author: self.words(), elements: self.many(6, Self::element), ..Default::default() },
            ..Default::default()
        }
    }

    pub fn words(&mut self) -> String {
        let long = "word ".repeat(30);
        self.one(&["", " ", "CPU", " a\nb ", "\0 x", &long]).into()
    }

    pub fn element(&mut self) -> Element {
        Element {
            kind: self.one(&[ElementKind::Number, ElementKind::Arc, ElementKind::Text]),
            x: self.next() as i32,
            sensor_id: self.sensor(),
            low: self.chance(0.5).then(|| self.temperature()),
            high: self.chance(0.5).then(|| self.temperature()),
            text: self.chance(0.5).then(|| self.words()),
            colors: self.many(6, Self::color),
            ..Default::default()
        }
    }

    /// Some of the slides have slides themselves, which nobody can show.
    pub fn screen_with_slides(&mut self) -> ScreenConfig {
        let mut screen = self.screen();
        screen.slides = self.many(4, |any| Slide { seconds: any.next() as u32, screen: any.screen() });
        if let Some(first) = screen.slides.first_mut() {
            first.screen.slides = vec![Slide::default()];
            first.screen.face = self.one(&[ScreenFace::Slides, ScreenFace::Design]);
        }
        screen
    }

    pub fn cooling(&mut self) -> CoolingConfig {
        CoolingConfig { active_profile_id: self.id(), profiles: self.many(5, Self::profile), critical_coolant: self.temperature() }
    }

    pub fn effect(&mut self) -> EffectSettings {
        EffectSettings {
            kind: self.one(&EffectKind::ALL),
            colors: self.many(10, Self::color),
            speed: self.percent(),
            reverse: self.chance(0.5),
            sensor_id: self.sensor(),
            low: self.temperature(),
            high: self.temperature(),
        }
    }

    pub fn config(&mut self) -> NoCueConfig {
        let zone_overrides: BTreeMap<_, _> =
            self.many(8, |any| (format!("{}{}{}", any.id(), any.one(&["/", ""]), any.below(99)), any.effect())).into_iter().collect();
        NoCueConfig {
            version: self.below(4) as u32,
            cooling: self.cooling(),
            lighting: LightingConfig { enabled: self.chance(0.9), brightness: self.percent(), effect: self.effect(), zone_overrides },
            screen: self.screen_with_slides(),
            screens: self.many(4, |any| (any.id(), any.screen_with_slides())).into_iter().collect(),
            devices: self.many(4, |any| (any.id(), any.device())).into_iter().collect(),
            general: GeneralConfig { fahrenheit: self.chance(0.5) },
            groups: self.many(4, Self::group),
            scenes: self.many(4, Self::scene),
            scene: Chosen { id: self.chance(0.7).then(|| self.id()), at: self.next() },
        }
    }

    pub fn scene(&mut self) -> Scene {
        Scene {
            id: self.id(),
            name: self.id(),
            profile_id: self.chance(0.7).then(|| self.id()),
            lighting: self.chance(0.5).then(|| LightingConfig { brightness: self.percent(), effect: self.effect(), ..Default::default() }),
            screen: self.chance(0.5).then(|| self.screen_with_slides()),
            screens: self.many(2, |any| (any.id(), any.screen())).into_iter().collect(),
            options: self.many(3, |any| (any.id(), any.device().options)).into_iter().collect(),
            cues: self.many(6, Self::cue),
            require_all: self.chance(0.3),
        }
    }

    pub fn cue(&mut self) -> Cue {
        let program =
            self.one(&["", "game.exe", " \"C:/Games/Game.exe\" ", "\\\\pc\\games\\", "a\nb.exe", "\0", "/", &"x/".repeat(600)]).to_string();
        match self.below(9) {
            0 | 1 => Cue::Front(program),
            2 => Cue::Running(program),
            3 => Cue::Locked,
            4 => Cue::Dark,
            6 => Cue::Weekly { from: self.next() as u16 % 1440, until: self.next() as u16 % 1440, days: self.next() as u8 },
            7 => Cue::Sensor { id: self.id(), above: self.chance(0.5), threshold: self.next() as i16 as i32, margin: self.next() as u16 },
            8 => Cue::Alert { critical: self.chance(0.5) },
            _ => Cue::Daily { from: self.next() as u16, until: self.one(&[0, 1440, 1439, u16::MAX]) },
        }
    }
}
