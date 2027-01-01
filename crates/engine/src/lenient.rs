// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads settings one value at a time. serde fills in what is missing, but rejects the whole text for a single bad value, and a colour is
//! not worth that. Here a value that cannot be read takes its default.
//!
//! Not so for cooling. Whatever took the place of a bad value there would be other fan speeds than the user has chosen, and nobody would
//! notice. A single one is enough to refuse the text, so that the backup, which has everything but the last change, can take its place. The
//! same goes for whether noCUE may control a cooler at all, for the profile of a scene and what brings it up, for the scene that the user has
//! chosen, and for groups of fans.
//!
//! Every field is named, so a new one in Core cannot be forgotten here.
use std::{cell::Cell, collections::BTreeMap, ops::RangeInclusive};

use nocue_core::{
    color::Rgb,
    config::{
        CONFIG_VERSION, ChannelRule, CoolingConfig, CoolingProfile, CurvePoint, DeviceConfig, EffectSettings, FanGroup, GeneralConfig,
        LightingConfig, MAX_GROUPS, MAX_SLIDES, NoCueConfig, ScreenConfig, ScreenFace, Slide,
    },
    option::Options,
    scene::{Chosen, Cue, MAX_CUES, MAX_SCENES, Scene},
    screen::{Design, Element, MAX_ELEMENTS},
};
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;

use crate::rules::{self, HOTTEST_POINT, is_channel_key};

/// noCUE never saves more than a megabyte. Longer text is something else.
const MAX_LENGTH: usize = 4_000_000;

/// With more unreadable values than this, an older copy serves the user better than what is left of this one.
const MAX_BAD_VALUES: usize = 1000;

const UNREADABLE: &str = "The settings are damaged and could not be read. Go back to an older copy.";

/// The settings as far as they can be read, but not yet normalised. Errors are written for the user.
pub(crate) fn read(json: &str) -> Result<NoCueConfig, String> {
    // Notepad can put a byte order mark in front.
    let json = json.trim_start_matches('\u{feff}');
    if json.len() > MAX_LENGTH {
        return Err("The settings are too large to be noCUE settings, so they were not used.".into());
    }
    let plain;
    let (text, values) = match serde_json::from_str(json) {
        Ok(values) => (json, values),
        Err(_) => {
            plain = without_comments(json);
            let values = serde_json::from_str(&plain).map_err(|e| match e.classify() {
                serde_json::error::Category::Data => UNREADABLE.into(),
                _ => damaged_near(e.line()),
            })?;
            (plain.as_str(), values)
        }
    };
    let bad = Bad::new(text);
    let all = Values { values, bad: &bad };
    if all.number("version").is_some_and(|version| version > f64::from(CONFIG_VERSION)) {
        return Err("These settings were saved by a newer version of noCUE. Update noCUE to use them.".into());
    }
    let bad_cooling = Bad::new(text);
    let strict = |name: &str| all.values.get(name).and_then(|value| Values::open(value, &bad_cooling));
    let cooling = strict("cooling").map(|from| cooling(&from));
    let chosen = strict("scene").map(|from| chosen(&from));
    // The rest is read here only to see whether it can be read.
    for device in strict("devices").iter().flat_map(|devices| devices.values.values()) {
        let _: Option<Option<bool>> = Values::open(device, &bad_cooling).and_then(|device| device.get("control"));
    }
    let rows = |name: &str| all.values.get(name).map(|value| rows(value, &bad_cooling)).unwrap_or_default();
    let scenes = rows("scenes");
    for scene in scenes.iter().filter_map(|scene| Values::open(scene, &bad_cooling)) {
        // When it comes up decides how fast the fans run, if it has a profile, and so does whether it is the one that was chosen.
        if scene.get::<Option<String>>("profileId").flatten().is_some() {
            let _ = scene.get::<String>("id");
            let _ = scene.get::<bool>("requireAll");
            scene.list("cues").unwrap_or_default().into_iter().for_each(|cue| _ = scene.read::<Cue>(cue));
        }
    }
    // Which fans are in a group decides that as well.
    let groups = rows("groups");
    for one in groups.iter().filter_map(|one| Values::open(one, &bad_cooling)) {
        let _ = (one.get::<String>("id"), one.get::<Vec<String>>("fans"));
    }
    if bad_cooling.count.get() > 0 {
        return Err(damaged_near(bad_cooling.line.get()));
    }
    let config = NoCueConfig {
        version: CONFIG_VERSION,
        cooling: cooling.unwrap_or_default(),
        lighting: all.part("lighting", lighting),
        screen: all.part("screen", screen),
        screens: all.map("screens", |_| true, screen),
        devices: all.map("devices", |_| true, device),
        general: all.part("general", general),
        groups: groups.into_iter().filter_map(|one| all.open_part(one)).take(MAX_GROUPS).map(|one| group(&one)).collect(),
        // One after another, and only as many as there is room for.
        scenes: scenes.into_iter().filter_map(|one| all.open_part(one)).take(MAX_SCENES).map(|one| scene(&one)).collect(),
        scene: chosen.unwrap_or_default(),
    };
    if bad.count.get() > MAX_BAD_VALUES { Err(UNREADABLE.into()) } else { Ok(config) }
}

fn rows<'a>(value: &'a RawValue, bad: &Bad<'_>) -> Vec<&'a RawValue> {
    serde_json::from_str(value.get()).unwrap_or_else(|_| {
        bad.add(value);
        Vec::new()
    })
}

fn damaged_near(line: usize) -> String {
    format!("The settings are damaged near line {line} and could not be read. Correct that line or go back to an older copy.")
}

fn cooling(from: &Values<'_>) -> CoolingConfig {
    let usual = CoolingConfig::default();
    let active = from.get("activeProfileId").unwrap_or(usual.active_profile_id);
    let rows = from.list("profiles").unwrap_or_default().into_iter().filter_map(|one| from.open_part(one)).map(|one| profile(&one));
    CoolingConfig {
        // The rules would drop the others anyway, but there may be hundreds of thousands of them.
        profiles: rules::select(rows, &active).0,
        active_profile_id: active,
        critical_coolant: from.within("criticalCoolant", TEMPERATURES).unwrap_or(usual.critical_coolant),
    }
}

fn profile(from: &Values<'_>) -> CoolingProfile {
    CoolingProfile {
        id: from.get("id").unwrap_or_default(),
        name: from.get("name").unwrap_or_default(),
        built_in: from.get("builtIn").unwrap_or_default(),
        pump: from.part("pump", rule),
        fans: from.part("fans", rule),
        overrides: overrides(from),
        groups: from.map("groups", |id| !id.is_empty(), rule),
        of_groups: BTreeMap::new(),
    }
}

/// They had another name when noCUE knew only one controller. If somebody has put both there, the new one counts.
fn overrides(from: &Values<'_>) -> BTreeMap<String, ChannelRule> {
    let mut all = from.map("fanOverrides", is_channel_key, rule);
    all.extend(from.map("overrides", is_channel_key, rule));
    all
}

fn rule(from: &Values<'_>) -> ChannelRule {
    let usual = ChannelRule::default();
    ChannelRule {
        kind: from.get("kind").unwrap_or(usual.kind),
        fixed_percent: from.percent("fixedPercent").unwrap_or(usual.fixed_percent),
        target_rpm: from.get("targetRpm"),
        sensor_id: from.get("sensorId").unwrap_or(usual.sensor_id),
        points: from.list("points").unwrap_or_default().into_iter().filter_map(|one| point(from, one)).collect(),
    }
}

/// Without a speed it is full speed. But a point that does not say where it belongs cannot be read.
fn point<'a>(from: &Values<'a>, one: &'a RawValue) -> Option<CurvePoint> {
    let values = from.open_part(one)?;
    let temperature = from.count(one, values.within("temperature", TEMPERATURES))?;
    Some(CurvePoint { temperature, percent: values.percent("percent").unwrap_or(100) })
}

fn lighting(from: &Values<'_>) -> LightingConfig {
    let usual = LightingConfig::default();
    LightingConfig {
        enabled: from.get("enabled").unwrap_or(usual.enabled),
        brightness: from.percent("brightness").unwrap_or(usual.brightness),
        effect: from.part("effect", effect),
        zone_overrides: from.map("zoneOverrides", |_| true, effect),
    }
}

fn effect(from: &Values<'_>) -> EffectSettings {
    let usual = EffectSettings::default();
    EffectSettings {
        kind: from.get("kind").unwrap_or(usual.kind),
        colors: from.list("colors").map_or(usual.colors, |all| all.into_iter().filter_map(|one| from.read::<Rgb>(one)).collect()),
        speed: from.percent("speed").unwrap_or(usual.speed),
        reverse: from.get("reverse").unwrap_or(usual.reverse),
        sensor_id: from.get("sensorId").unwrap_or(usual.sensor_id),
        low: from.number("low").unwrap_or(usual.low),
        high: from.number("high").unwrap_or(usual.high),
    }
}

fn screen(from: &Values<'_>) -> ScreenConfig {
    // One slide after another, and only as many as there is room for: a short text can hold hundreds of thousands.
    let slides = from.list("slides").unwrap_or_default().into_iter().filter_map(|one| from.open_part(one)).map(|one| slide(&one));
    ScreenConfig { slides: slides.filter(|slide| slide.screen.face != ScreenFace::Slides).take(MAX_SLIDES).collect(), ..face(from) }
}

/// A slide has no slides of its own. Reading them all the same would go as deep as the text does, and the stack is not that deep.
fn slide(from: &Values<'_>) -> Slide {
    Slide { seconds: from.get("seconds").unwrap_or(Slide::default().seconds), screen: from.part("screen", face) }
}

fn design(from: &Values<'_>) -> Design {
    let usual = Design::default();
    Design {
        name: from.get("name").unwrap_or_default(),
        author: from.get("author").unwrap_or_default(),
        accent: from.get("accent").unwrap_or(usual.accent),
        second: from.get("second").unwrap_or(usual.second),
        text: from.get("text").unwrap_or(usual.text),
        background: from.get("background").unwrap_or_default(),
        elements: elements(from, "elements"),
    }
}

fn elements(from: &Values<'_>, name: &str) -> Vec<Element> {
    from.list(name).unwrap_or_default().into_iter().filter_map(|one| from.read(one)).take(MAX_ELEMENTS).collect()
}

/// Everything on a screen except the slides.
fn face(from: &Values<'_>) -> ScreenConfig {
    let usual = ScreenConfig::default();
    ScreenConfig {
        enabled: from.get("enabled").unwrap_or(usual.enabled),
        brightness: from.percent("brightness").unwrap_or(usual.brightness),
        // A quarter turn back is three forward.
        rotation: from.number("rotation").map_or(usual.rotation, |turn| turn.round().rem_euclid(360.0) as u16),
        face: from.get("face").unwrap_or(usual.face),
        primary_sensor_id: from.get("primarySensorId").unwrap_or(usual.primary_sensor_id),
        secondary_sensor_id: from.get("secondarySensorId").unwrap_or(usual.secondary_sensor_id),
        accent: from.get("accent").unwrap_or(usual.accent),
        background: from.get("background").unwrap_or(usual.background),
        text: from.get("text").unwrap_or(usual.text),
        media_id: from.get("mediaId").unwrap_or(usual.media_id),
        framing: from.get("framing").unwrap_or(usual.framing),
        show_reading: from.get("showReading").unwrap_or(usual.show_reading),
        overlay: elements(from, "overlay"),
        clock_24_hour: from.get("clock24Hour").unwrap_or(usual.clock_24_hour),
        design: from.part("design", design),
        slides: Vec::new(),
    }
}

fn device(from: &Values<'_>) -> DeviceConfig {
    DeviceConfig {
        name: from.get("name").unwrap_or_default(),
        parts: from.map_with("parts", |_| true, |value| from.read(value)),
        control: from.get("control").unwrap_or_default(),
        options: from.map_with("options", |_| true, |value| from.read(value)),
    }
}

fn group(from: &Values<'_>) -> FanGroup {
    FanGroup {
        id: from.get("id").unwrap_or_default(),
        name: from.get("name").unwrap_or_default(),
        radiator_of: from.get("radiatorOf").unwrap_or_default(),
        fans: from.get("fans").unwrap_or_default(),
    }
}

fn scene(from: &Values<'_>) -> Scene {
    let require_all = from.get("requireAll").unwrap_or_default();
    let raw = from.list("cues").unwrap_or_default();
    let count = raw.len();
    let mut cues: Vec<_> = raw.into_iter().filter_map(|one| from.read::<Cue>(one)).take(MAX_CUES).collect();
    if require_all && count != cues.len() {
        cues.clear();
    }
    Scene {
        id: from.get("id").unwrap_or_default(),
        name: from.get("name").unwrap_or_default(),
        profile_id: from.get("profileId").unwrap_or_default(),
        lighting: from.optional("lighting", lighting),
        screen: from.optional("screen", screen),
        screens: from.map("screens", |_| true, screen),
        options: from.map("options", |_| true, options),
        require_all,
        cues,
    }
}

fn options(from: &Values<'_>) -> Options {
    from.values.iter().filter_map(|(id, value)| Some((id.clone(), from.read(value)?))).collect()
}

fn chosen(from: &Values<'_>) -> Chosen {
    Chosen { id: from.get("id").unwrap_or_default(), at: from.get("at").unwrap_or_default() }
}

fn general(from: &Values<'_>) -> GeneralConfig {
    GeneralConfig { fahrenheit: from.get("fahrenheit").unwrap_or_default() }
}

/// The temperatures that a curve or the critical limit can have. noCUE has never written another one.
const TEMPERATURES: RangeInclusive<f64> = 0.0..=HOTTEST_POINT;

/// Counts the values that were there but could not be read, and remembers where the first one was.
struct Bad<'a> {
    text: &'a str,
    count: Cell<usize>,
    line: Cell<usize>,
}

impl<'a> Bad<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, count: Cell::new(0), line: Cell::new(0) }
    }

    fn add(&self, value: &RawValue) {
        if self.count.get() == 0 {
            // The value is a piece of the text, so the distance of their addresses is where it starts.
            let start = value.get().as_ptr().addr().saturating_sub(self.text.as_ptr().addr());
            let above = self.text.get(..start).unwrap_or_default().matches('\n').count();
            self.line.set(above.saturating_add(1));
        }
        self.count.set(self.count.get().saturating_add(1));
    }
}

/// The values of one JSON object, checked for syntax but not yet read. Reading gives `None` for a value that is missing or cannot be read.
struct Values<'a> {
    values: BTreeMap<String, &'a RawValue>,
    bad: &'a Bad<'a>,
}

impl<'a> Values<'a> {
    fn open(value: &'a RawValue, bad: &'a Bad<'a>) -> Option<Self> {
        let values = serde_json::from_str(value.get()).map_err(|_| bad.add(value)).ok()?;
        Some(Self { values, bad })
    }

    fn open_part(&self, value: &'a RawValue) -> Option<Self> {
        Self::open(value, self.bad)
    }

    fn get<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        self.values.get(name).and_then(|value| self.read(value))
    }

    fn read<T: DeserializeOwned>(&self, value: &RawValue) -> Option<T> {
        self.count(value, serde_json::from_str(value.get()).ok().or_else(|| with_small_start(value)))
    }

    /// Also 1e999, which serde calls out of range. It becomes an endless number, and the rules know what to do with one.
    fn number(&self, name: &str) -> Option<f64> {
        let value = self.values.get(name)?;
        let number = Some(value.get()).filter(|text| text.starts_with(|c: char| c == '-' || c.is_ascii_digit()));
        self.count(value, number.and_then(|text| text.parse().ok()))
    }

    /// A number that cannot be right counts as bad. It is passed on all the same, because outside of cooling the nearest one that can be
    /// right will do, and that is what the rules make of it.
    fn within(&self, name: &str, range: RangeInclusive<f64>) -> Option<f64> {
        let number = self.number(name)?;
        if let Some(value) = self.values.get(name).filter(|_| !range.contains(&number)) {
            self.bad.add(value);
        }
        Some(number)
    }

    /// People write 45.5 by hand, which has an obvious nearest value.
    fn percent(&self, name: &str) -> Option<u8> {
        self.within(name, 0.0..=100.0).map(|value| value.round() as u8)
    }

    fn list(&self, name: &str) -> Option<Vec<&'a RawValue>> {
        let value: &'a RawValue = self.values.get(name)?;
        self.count(value, serde_json::from_str(value.get()).ok())
    }

    fn part<T: Default>(&self, name: &str, read: fn(&Values<'_>) -> T) -> T {
        self.values.get(name).and_then(|value| self.open_part(value)).map_or_else(T::default, |part| read(&part))
    }

    /// For what may be left out, or given as `null`.
    fn optional<T>(&self, name: &str, read: fn(&Values<'_>) -> T) -> Option<T> {
        let value = self.values.get(name).filter(|value| value.get() != "null")?;
        self.open_part(value).map(|part| read(&part))
    }

    fn map<T>(&self, name: &str, is_key: fn(&str) -> bool, read: fn(&Values<'_>) -> T) -> BTreeMap<String, T> {
        self.map_with(name, is_key, |value| self.open_part(value).map(|entry| read(&entry)))
    }

    /// Entries with a key or a value that cannot be read are left out.
    fn map_with<T>(&self, name: &str, is_key: fn(&str) -> bool, read: impl Fn(&'a RawValue) -> Option<T>) -> BTreeMap<String, T> {
        let entries = self.values.get(name).and_then(|value| self.open_part(value)).map(|map| map.values).unwrap_or_default();
        let entry = |(key, value): (String, &'a RawValue)| {
            self.count(value, is_key(&key).then_some(()))?;
            Some((key, read(value)?))
        };
        entries.into_iter().filter_map(entry).collect()
    }

    fn count<T>(&self, value: &RawValue, read: Option<T>) -> Option<T> {
        if read.is_none() {
            self.bad.add(value);
        }
        read
    }
}

/// The C# version wrote names like "Curve" and "RainbowWave" with a capital.
fn with_small_start<T: DeserializeOwned>(value: &RawValue) -> Option<T> {
    let name = value.get().strip_prefix('"')?;
    let first = name.chars().next().filter(char::is_ascii_uppercase)?;
    serde_json::from_str(&format!("\"{}{}", first.to_ascii_lowercase(), name.strip_prefix(first)?)).ok()
}

/// People who edit the settings by hand leave notes, and a comma after the last entry. JSON allows neither. Line breaks stay where they are,
/// for the line number in a message.
fn without_comments(json: &str) -> String {
    let mut plain = String::with_capacity(json.len());
    let mut chars = json.chars().peekable();
    // A comma, and the blanks after it, wait here until it is clear whether anything follows.
    let (mut comma, mut blanks) = (false, String::new());
    while let Some(c) = chars.next() {
        if c == '/' && chars.next_if_eq(&'/').is_some() {
            while chars.next_if(|&c| c != '\n').is_some() {}
        } else if c == '/' && chars.next_if_eq(&'*').is_some() {
            let mut last = ' ';
            for c in chars.by_ref() {
                if c == '\n' {
                    blanks.push(c);
                }
                if last == '*' && c == '/' {
                    break;
                }
                last = c;
            }
        } else if c.is_ascii_whitespace() {
            blanks.push(c);
        } else {
            if comma && !matches!(c, ']' | '}') {
                plain.push(',');
            }
            plain.push_str(&blanks);
            blanks.clear();
            comma = c == ',';
            if !comma {
                plain.push(c);
            }
            if c == '"' {
                let mut escaped = false;
                for c in chars.by_ref() {
                    plain.push(c);
                    if c == '"' && !escaped {
                        break;
                    }
                    escaped = c == '\\' && !escaped;
                }
            }
        }
    }
    if comma {
        plain.push(',');
    }
    plain
}
