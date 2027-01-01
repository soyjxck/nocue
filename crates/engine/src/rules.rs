// SPDX-License-Identifier: GPL-3.0-or-later
//! Makes any settings safe to run. Where a damaged value could make cooling weaker, its replacement is full speed.
use std::{
    collections::{BTreeMap, HashSet},
    ops::RangeInclusive,
};

use nocue_core::{
    color::Rgb,
    config::{
        CONFIG_VERSION, CRITICAL_COOLANT, ChannelRule, ConfigRules, CoolingConfig, CoolingProfile, CurvePoint, DeviceConfig,
        EffectSettings, FanGroup, LightingConfig, MAX_COLORS, MAX_GROUP_FANS, MAX_GROUPS, MAX_NAME, MAX_POINTS, MAX_PROFILES, NoCueConfig,
        RuleKind, ScreenConfig, Slide,
    },
    device::MIN_PUMP_PERCENT,
    option::{OptionValue, Options},
    scene::{Chosen, Cue, MAX_CUES, MAX_SCENES, Scene},
    screen::{Design, Element, MAX_WORDS},
    store::is_media_id,
};

use crate::{
    catalog::{self, by_temperature, place},
    lenient,
};

/// Of the user's effects for single zones and devices.
pub(crate) const MAX_ZONES: usize = 500;
/// Of a profile's rules for single channels and devices.
pub(crate) const MAX_OVERRIDES: usize = 500;
pub(crate) const MAX_DEVICES: usize = 200;
/// Of the options of one device, and of the names of its parts.
pub(crate) const MAX_DEVICE_ENTRIES: usize = 200;
/// Characters in the id of a profile or a scene.
pub(crate) const MAX_ID: usize = 64;
/// Characters in what comes from a driver: the ids of devices, zones, options and choices.
const MAX_KEY: usize = 200;
/// Characters in "deviceId/part", which is what a sensor or a zone can be called.
pub(crate) const MAX_PART_KEY: usize = 2 * MAX_KEY + 1;
pub(crate) const HOTTEST_POINT: f64 = 120.0;
/// Characters in the path of a program. Windows itself has trouble with longer ones.
const MAX_PATH: usize = 1000;
const MINUTES_OF_A_DAY: u16 = 24 * 60;

#[derive(Clone, Copy, Debug, Default)]
pub struct Rules;

impl Rules {
    pub fn new() -> Self {
        Self
    }
}

impl ConfigRules for Rules {
    fn normalize(&self, config: NoCueConfig) -> NoCueConfig {
        // Some ids are others after this, so whoever points at something is led there by its place.
        let chosen = config.scene.id.and_then(|id| place(&config.scenes, |scene| &scene.id, &id));
        let (mut cooling, former_ids) = with_former_ids(config.cooling);
        let former_groups: Vec<_> = config.groups.iter().map(|group| group.id.clone()).collect();
        let groups = groups(config.groups);
        for profile in &mut cooling.profiles {
            // The rule of a group goes with it. Nobody could see or change that of one that is gone.
            let follow = |(id, rule): (String, _)| Some((groups.get(place(&former_groups, String::as_str, &id)?)?.id.clone(), rule));
            profile.groups = std::mem::take(&mut profile.groups).into_iter().filter_map(follow).collect();
        }
        let scenes = scenes(config.scenes, &cooling, &former_ids);
        // Every field is named, so a new one in Core cannot be forgotten here.
        NoCueConfig {
            version: CONFIG_VERSION,
            lighting: lighting(config.lighting),
            screen: screen(config.screen),
            screens: by_device(config.screens, |own| Some(screen(own))),
            devices: by_device(config.devices, device),
            general: config.general,
            groups,
            scene: Chosen { id: chosen.and_then(|place| scenes.get(place)).map(|scene| scene.id.clone()), at: config.scene.at },
            scenes,
            cooling,
        }
    }

    fn to_json(&self, config: &NoCueConfig) -> String {
        // Plain data with text for keys: serde has nothing here that it could refuse.
        serde_json::to_string(&self.normalize(config.clone())).unwrap_or_default()
    }

    fn parse(&self, json: &str) -> Result<NoCueConfig, String> {
        lenient::read(json).map(|config| self.normalize(config))
    }
}

pub(crate) fn cooling(given: CoolingConfig) -> CoolingConfig {
    with_former_ids(given).0
}

/// Also the id that each of the profiles had until now.
fn with_former_ids(given: CoolingConfig) -> (CoolingConfig, Vec<String>) {
    let (rows, active) = select(given.profiles, &given.active_profile_id);
    let former_ids = rows.iter().map(|row| row.id.clone()).collect();
    let built_in = catalog::built_in().iter().map(|p| catalog::key(&p.id)).collect();
    let profiles = with_own_ids(rows.into_iter().map(profile).collect(), |profile| &mut profile.id, built_in, "profile");
    // The active one is followed by its place, because its id may be another one now.
    let active = active.and_then(|row| profiles.get(row)).unwrap_or_else(|| catalog::preset(&given.active_profile_id));
    let clean = CoolingConfig {
        active_profile_id: active.id.clone(),
        critical_coolant: number(given.critical_coolant, CRITICAL_COOLANT, CoolingConfig::default().critical_coolant),
        profiles,
    };
    (clean, former_ids)
}

/// The profiles there is room for, and the place of the active one among them. If that one comes later in the list, it takes the last
/// place. The others are dropped as they come, so a list without an end takes time but no memory.
pub(crate) fn select(given: impl IntoIterator<Item = CoolingProfile>, id: &str) -> (Vec<CoolingProfile>, Option<usize>) {
    let mut kept = Vec::new();
    let (mut best, mut active) = (0, None);
    for profile in given {
        // A copy of a built-in profile holds nothing of the user's. Renaming it would add another one at every save.
        if profile.built_in && catalog::find(catalog::built_in(), &profile.id).is_some() {
            continue;
        }
        let place = kept.len().min(MAX_PROFILES - 1);
        let likeness = catalog::likeness(&profile.id, id);
        if likeness > best {
            (best, active) = (likeness, Some(place));
            kept.truncate(place);
        }
        if kept.len() < MAX_PROFILES {
            kept.push(profile);
        }
    }
    (kept, active)
}

/// Everything except giving it an id of its own.
pub(crate) fn profile(given: CoolingProfile) -> CoolingProfile {
    CoolingProfile {
        id: text(&given.id, MAX_ID),
        name: text_or(&given.name, MAX_NAME, "Unnamed profile"),
        built_in: false,
        pump: rule(given.pump, MIN_PUMP_PERCENT),
        fans: rule(given.fans, 0),
        // Whether a channel is a pump shows only when it is there. The controller keeps the pump's minimum in any case.
        overrides: given
            .overrides
            .into_iter()
            .filter(|(key, _)| is_channel_key(key))
            .take(MAX_OVERRIDES)
            .map(|(key, own)| (key, rule(own, 0)))
            .collect(),
        groups: given.groups.into_iter().filter(|(id, _)| is_group(id)).take(MAX_GROUPS).map(|(id, own)| (id, rule(own, 0))).collect(),
        of_groups: given.of_groups.into_iter().map(|(fan, own)| (fan, rule(own, 0))).collect(),
    }
}

fn is_group(id: &str) -> bool {
    !id.is_empty() && text(id, MAX_ID) == id
}

/// No fan is in two of them: the first one keeps it.
fn groups(given: Vec<FanGroup>) -> Vec<FanGroup> {
    let mut taken = HashSet::new();
    let mut clean = |group: FanGroup| FanGroup {
        id: text(&group.id, MAX_ID),
        name: text_or(&group.name, MAX_NAME, "Unnamed group"),
        radiator_of: group.radiator_of.filter(|device| is_id(device)),
        fans: group
            .fans
            .into_iter()
            .filter(|fan| fan.contains('/') && is_channel_key(fan) && taken.insert(fan.clone()))
            .take(MAX_GROUP_FANS)
            .collect(),
    };
    with_own_ids(given.into_iter().take(MAX_GROUPS).map(&mut clean).collect(), |group| &mut group.id, HashSet::new(), "group")
}

/// "deviceId/key", the id of a device alone, or a number alone. That is written in one way only: "01" or "+1" would be the same channel twice.
pub(crate) fn is_channel_key(key: &str) -> bool {
    match key.split_once('/') {
        Some((device, channel)) => is_id(device) && is_id(channel),
        // What looks like a number is never a device.
        None if key.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.')) => {
            key.parse::<u8>().is_ok_and(|index| index.to_string() == key)
        }
        None => is_id(key),
    }
}

/// What a driver may call a device, or something on it. Cutting an id short would point it at nothing, so odd ones go.
fn is_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('/') && text(id, MAX_KEY) == id
}

/// Whoever has an id that is still free keeps it. New ones are made up after that, or one of them could be the id of an entry further down.
fn with_own_ids<T>(mut all: Vec<T>, id_of: fn(&mut T) -> &mut String, mut taken: HashSet<String>, otherwise: &str) -> Vec<T> {
    let others: Vec<_> = all.iter_mut().map(id_of).filter(|id| id.is_empty() || !taken.insert(catalog::key(id))).collect();
    for id in others {
        let wanted = text_or(id, MAX_ID, otherwise);
        let start = text(&wanted, MAX_ID - 8);
        let mut names = std::iter::once(wanted).chain((2..=u32::MAX).map(|n| format!("{start}-{n}")));
        *id = names.find(|name| taken.insert(catalog::key(name))).unwrap_or_default();
    }
    all
}

/// `cooling` is safe already. A scene whose profile is gone leaves the cooling as it is.
fn scenes(given: Vec<Scene>, cooling: &CoolingConfig, former_ids: &[String]) -> Vec<Scene> {
    let clean = |scene: Scene| Scene {
        id: text(&scene.id, MAX_ID),
        name: text_or(&scene.name, MAX_NAME, "Unnamed scene"),
        profile_id: scene.profile_id.and_then(|id| {
            let own = place(former_ids, String::as_str, &id).and_then(|place| cooling.profiles.get(place));
            Some(own.or_else(|| catalog::find(catalog::built_in(), &id))?.id.clone())
        }),
        lighting: scene.lighting.map(lighting),
        screen: scene.screen.map(screen),
        screens: by_device(scene.screens, |own| Some(screen(own))),
        options: by_device(scene.options, |own| Some(options(own)).filter(|own| !own.is_empty())),
        require_all: scene.require_all,
        cues: cues(scene.cues, scene.require_all),
    };
    with_own_ids(given.into_iter().take(MAX_SCENES).map(clean).collect(), |scene| &mut scene.id, HashSet::new(), "scene")
}

fn cues(given: Vec<Cue>, require_all: bool) -> Vec<Cue> {
    let clean = |cue| match cue {
        Cue::Front(name) => program(&name).map(Cue::Front),
        Cue::Running(name) => program(&name).map(Cue::Running),
        Cue::Locked | Cue::Dark | Cue::Alert { .. } => Some(cue),
        Cue::Sensor { ref id, threshold, .. } => {
            (!id.is_empty() && text(id, MAX_PART_KEY) == *id && (-1000..=1_000_000).contains(&threshold)).then_some(cue)
        }
        Cue::Weekly { from, until, days } => {
            if from >= MINUTES_OF_A_DAY || until >= MINUTES_OF_A_DAY || from == until || !(1..=127).contains(&days) {
                None
            } else if days == 127 {
                Some(Cue::Daily { from, until })
            } else {
                Some(cue)
            }
        }
        Cue::Daily { from, until } => {
            let (from, until) = (from % MINUTES_OF_A_DAY, until % MINUTES_OF_A_DAY);
            // It would never be that time.
            (from != until).then_some(Cue::Daily { from, until })
        }
    };
    let mut kept = Vec::new();
    for cue in given {
        // Losing one required condition would let a scene (including its cooling profile) run too often.
        let Some(cue) = clean(cue) else {
            if require_all {
                return Vec::new();
            }
            continue;
        };
        if !kept.contains(&cue) {
            if kept.len() == MAX_CUES {
                return if require_all { Vec::new() } else { kept };
            }
            kept.push(cue);
        }
    }
    kept
}

/// As Windows writes it. Some people copy a path with quotes around it, or out of a shortcut, where more can follow. A long one cannot be cut
/// short: it counts from its end.
fn program(given: &str) -> Option<String> {
    let path = text(given, usize::MAX).replace('/', "\\");
    let around = |c: char| c.is_whitespace() || matches!(c, '"' | '\\');
    let path = path.trim_start_matches(around).split('"').next()?.trim_end_matches(around);
    (1..=MAX_PATH).contains(&path.chars().count()).then(|| path.into())
}

fn rule(given: ChannelRule, lowest: u8) -> ChannelRule {
    let target_rpm = given.target_rpm.filter(|rpm| nocue_core::config::FAN_RPM.contains(rpm));
    if given.kind == RuleKind::Rpm && target_rpm.is_none() {
        return ChannelRule::default();
    }
    let mut points = points(given.points, lowest);
    if points.is_empty() && given.kind == RuleKind::Curve {
        points = vec![CurvePoint::new(30.0, 100), CurvePoint::new(50.0, 100)];
    }
    ChannelRule {
        kind: given.kind,
        // Older settings readers treat an unknown rule kind as Fixed.
        fixed_percent: if given.kind == RuleKind::Rpm { 100 } else { given.fixed_percent.clamp(lowest, 100) },
        target_rpm,
        sensor_id: text_or(&given.sensor_id, MAX_PART_KEY, &ChannelRule::default().sensor_id),
        points,
    }
}

/// Whatever has to be changed here, between 0 and 120 °C the curve is never slower than the one that was given.
fn points(mut given: Vec<CurvePoint>, lowest: u8) -> Vec<CurvePoint> {
    let temperatures = || given.iter().map(|p| p.temperature).filter(|t| t.is_finite());
    let Some(coolest) = temperatures().reduce(f64::min) else { return Vec::new() };
    let sorted = temperatures().is_sorted();
    // A point that lost its temperature belongs somewhere after the one before it, so its speed counts from there. In a list without order
    // it could be anywhere, so it counts from the start.
    let mut before = coolest;
    for point in &mut given {
        if !point.temperature.is_finite() {
            point.temperature = if sorted { before } else { coolest };
        }
        before = point.temperature;
        point.percent = point.percent.clamp(lowest, 100);
    }
    // Of two points at one temperature the faster one comes first and stays.
    given.sort_by(|a, b| by_temperature(a, b).then(b.percent.cmp(&a.percent)));
    let mut fastest = 0;
    for point in &mut given {
        fastest = point.percent.max(fastest);
        point.percent = fastest;
    }
    // The curve is cut where it crosses the coldest and the hottest temperature. Moving a point there would bend the line to its neighbour.
    let [cold, hot] = [0.0, HOTTEST_POINT].map(|border| CurvePoint::new(border, catalog::exact_speed(&given, border).ceil() as u8));
    for point in &mut given {
        if point.temperature < cold.temperature {
            *point = cold;
        } else if point.temperature > hot.temperature {
            *point = hot;
        }
    }
    given.dedup_by(|next, kept| next.temperature == kept.temperature);
    if given.len() > MAX_POINTS { shorten(&given) } else { given }
}

/// Each group becomes one point with its lowest temperature and its highest speed, so the shorter curve is never slower than the long one.
fn shorten(points: &[CurvePoint]) -> Vec<CurvePoint> {
    let start = |group: usize| group.saturating_mul(points.len()) / MAX_POINTS;
    (0..MAX_POINTS)
        .filter_map(|group| {
            let group = points.get(start(group)..start(group.saturating_add(1)))?;
            Some(CurvePoint::new(group.first()?.temperature, group.last()?.percent))
        })
        .collect()
}

fn lighting(given: LightingConfig) -> LightingConfig {
    let zones: BTreeMap<_, _> = given
        .zone_overrides
        .into_iter()
        // Keys are "deviceId/zoneId", or the id of a device alone. Cutting one short would point it at nothing, so odd ones go.
        .filter(|(key, _)| !key.is_empty() && !key.starts_with('/') && !key.ends_with('/') && text(key, MAX_PART_KEY) == *key)
        .take(MAX_ZONES)
        .map(|(key, own)| (key, effect(own)))
        .collect();
    LightingConfig { enabled: given.enabled, brightness: given.brightness.min(100), effect: effect(given.effect), zone_overrides: zones }
}

fn effect(given: EffectSettings) -> EffectSettings {
    let mut colors = given.colors;
    colors.truncate(MAX_COLORS);
    if colors.is_empty() {
        colors.push(Rgb::WHITE);
    }
    let usual = EffectSettings::default();
    let (a, b) = (number(given.low, 0.0..=10_000.0, usual.low), number(given.high, 0.0..=10_000.0, usual.high));
    let low = a.min(b);
    EffectSettings {
        kind: given.kind,
        colors,
        speed: given.speed.min(100),
        reverse: given.reverse,
        sensor_id: text_or(&given.sensor_id, MAX_PART_KEY, &usual.sensor_id),
        low,
        high: a.max(b).max(low + 1.0),
    }
}

fn screen(given: ScreenConfig) -> ScreenConfig {
    let usual = ScreenConfig::default();
    // What is safe in a design, an overlay and a list is laid down in Core. After that no slide has a list of its own any more.
    let given = given.with_safe_designs();
    let turn = given.rotation % 360;
    ScreenConfig {
        enabled: given.enabled,
        brightness: given.brightness.min(100),
        rotation: if turn.is_multiple_of(90) { turn } else { 0 },
        face: given.face,
        primary_sensor_id: text_or(&given.primary_sensor_id, MAX_PART_KEY, &usual.primary_sensor_id),
        secondary_sensor_id: text_or(&given.secondary_sensor_id, MAX_PART_KEY, &usual.secondary_sensor_id),
        accent: given.accent,
        background: given.background,
        text: given.text,
        media_id: given.media_id.filter(|id| is_media_id(id)),
        framing: given.framing,
        show_reading: given.show_reading,
        overlay: elements(given.overlay),
        clock_24_hour: given.clock_24_hour,
        design: Design {
            name: text(&given.design.name, MAX_WORDS),
            author: text(&given.design.author, MAX_WORDS),
            elements: elements(given.design.elements),
            ..given.design
        },
        slides: given.slides.into_iter().map(|slide| Slide { screen: screen(slide.screen), ..slide }).collect(),
    }
}

/// Core cuts what is written on them, but may leave a blank at one end, and the next time that one would go as well.
fn elements(given: Vec<Element>) -> Vec<Element> {
    given.into_iter().map(|element| Element { text: element.text.map(|words| text(&words, MAX_WORDS)), ..element }).collect()
}

fn by_device<T, U>(given: BTreeMap<String, T>, clean: fn(T) -> Option<U>) -> BTreeMap<String, U> {
    given.into_iter().filter(|(id, _)| is_id(id)).filter_map(|(id, own)| Some((id, clean(own)?))).take(MAX_DEVICES).collect()
}

/// Only the driver knows which options and parts there are, so they are only kept to a sane size. `None` when nothing is left of it.
fn device(given: DeviceConfig) -> Option<DeviceConfig> {
    let named = |name: &str| Some(text(name, MAX_NAME)).filter(|name| !name.is_empty());
    let clean = DeviceConfig {
        name: given.name.and_then(|name| named(&name)),
        parts: given
            .parts
            .into_iter()
            .filter(|(part, _)| is_id(part))
            .filter_map(|(part, name)| Some((part, named(&name)?)))
            .take(MAX_DEVICE_ENTRIES)
            .collect(),
        control: given.control,
        options: options(given.options),
    };
    (clean != DeviceConfig::default()).then_some(clean)
}

fn options(given: Options) -> Options {
    let is_sane = |id: &str, value: &OptionValue| {
        if matches!(id, "nexus.label1" | "nexus.label2" | "nexus.label3" | "nexus.label4" | "nexus.label5" | "nexus.label6") {
            return (nocue_core::option::OptionKind::Text { max: 32 }).fits(value);
        }
        is_id(id) && !matches!(value, OptionValue::Choice(choice) if !is_id(choice))
    };
    given.into_iter().filter(|(id, value)| is_sane(id, value)).take(MAX_DEVICE_ENTRIES).collect()
}

fn number(value: f64, range: RangeInclusive<f64>, otherwise: f64) -> f64 {
    if value.is_finite() { value.clamp(*range.start(), *range.end()) } else { otherwise }
}

/// One line without control characters, at most this many characters long.
pub(crate) fn text(given: &str, longest: usize) -> String {
    let line: String = given.chars().filter(|c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}')).collect();
    line.trim_start().chars().take(longest).collect::<String>().trim_end().into()
}

pub(crate) fn text_or(given: &str, longest: usize, otherwise: &str) -> String {
    Some(text(given, longest)).filter(|line| !line.is_empty()).unwrap_or_else(|| otherwise.into())
}
