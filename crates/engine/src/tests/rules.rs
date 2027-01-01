// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::HashSet;

use nocue_core::{
    color::Rgb,
    config::{
        CONFIG_VERSION, ChannelRule, ConfigRules, CoolingConfig, CoolingProfile, CurvePoint, DeviceConfig, EffectKind, EffectSettings,
        FanGroup, GeneralConfig, LightingConfig, MAX_POINTS, MAX_SLIDES, NoCueConfig, RuleKind, ScreenConfig, ScreenFace, Slide,
    },
    cooling::ProfileCatalog,
    option::OptionValue,
    scene::{Chosen, Cue, Scene},
    screen::{Background, Design, Element, Framing},
    sensor::ids,
};
use serde::Serialize;
use serde_json::Value;

use super::{Any, curve, drawn, fixed, telling_temperatures, with, with_fans};
use crate::{Catalog, Rules};

const RULES: Rules = Rules;

fn parse(json: &str) -> NoCueConfig {
    RULES.parse(json).unwrap_or_else(|problem| panic!("{problem}\n{json}"))
}

fn clean(cooling: CoolingConfig) -> CoolingConfig {
    RULES.normalize(NoCueConfig { cooling, ..Default::default() }).cooling
}

#[test]
fn rpm_survives_settings_roundtrip_and_corrupt_targets_revert_to_full() {
    let request = ChannelRule { kind: RuleKind::Rpm, fixed_percent: 10, target_rpm: Some(1350), ..Default::default() };
    let config = NoCueConfig { cooling: with_fans(request.clone()), ..Default::default() };
    let saved = RULES.to_json(&config);
    assert_eq!(parse(&saved).cooling.profiles[0].fans, ChannelRule { fixed_percent: 100, ..request });
    for invalid in ["0", "299", "6001"] {
        let broken = saved.replace("1350", invalid);
        assert_eq!(parse(&broken).cooling.profiles[0].fans, ChannelRule::default(), "{invalid}");
    }
    // A bad type or integer overflow invalidates the document so the settings store can try its backup.
    for invalid in ["null", "-1", "65536", "1.25", "false"] {
        assert!(RULES.parse(&saved.replace("1350", invalid)).is_err(), "{invalid}");
    }
}

fn clean_points(points: &[(f64, u8)]) -> Vec<(f64, u8)> {
    clean(with_fans(curve(ids::COOLANT, points))).profiles[0].fans.points.iter().map(|p| (p.temperature, p.percent)).collect()
}

/// Every value differs from its default, so that one which gets lost on the way is noticed.
pub fn example() -> NoCueConfig {
    let rule = |percent, sensor, points: &[_]| ChannelRule { fixed_percent: percent, ..curve(sensor, points) };
    let night = CoolingProfile {
        id: "night".into(),
        name: "Night".into(),
        built_in: false,
        pump: rule(65, ids::GPU_POWER, &[(30.0, 70), (45.0, 100)]),
        fans: rule(80, ids::CPU_TEMPERATURE, &[(28.0, 0), (36.5, 30), (48.0, 100)]),
        overrides: [
            ("2".into(), rule(40, ids::GPU_LOAD, &[(1.0, 2)])),
            ("5".into(), fixed(35)),
            ("cooler:1".into(), fixed(45)),
            ("cooler:1/0".into(), rule(70, "cooler:2/coolant", &[(30.0, 60), (50.0, 100)])),
        ]
        .into(),
        groups: [("front".into(), rule(45, ids::GPU_TEMPERATURE, &[(40.0, 25), (70.0, 100)]))].into(),
        of_groups: Default::default(),
    };
    let render = CoolingProfile { id: "render".into(), name: "Render farm".into(), pump: fixed(75), ..night.clone() };
    let effect = EffectSettings {
        kind: EffectKind::ColorWave,
        colors: vec![Rgb::new(255, 0, 0), Rgb::new(0, 0, 255)],
        speed: 30,
        reverse: true,
        sensor_id: ids::CPU_TEMPERATURE.into(),
        low: 28.0,
        high: 45.0,
    };
    let screen = ScreenConfig {
        enabled: false,
        brightness: 40,
        rotation: 90,
        face: ScreenFace::Dual,
        primary_sensor_id: ids::GPU_TEMPERATURE.into(),
        secondary_sensor_id: ids::GPU_LOAD.into(),
        accent: Rgb::new(1, 2, 3),
        background: Rgb::new(4, 5, 6),
        text: Rgb::new(7, 8, 9),
        media_id: Some("0123456789abcdef0123456789abcdef".into()),
        framing: Framing { zoom: 150, ..Default::default() },
        show_reading: true,
        overlay: vec![Element { text: Some("CPU".into()), sensor_id: ids::CPU_TEMPERATURE.into(), ..Default::default() }],
        clock_24_hour: false,
        design: Design {
            name: "Mine".into(),
            author: "Me".into(),
            accent: Rgb::new(1, 1, 1),
            second: Rgb::new(2, 2, 2),
            text: Rgb::new(3, 3, 3),
            background: Background { color: Rgb::new(4, 4, 4), ..Default::default() },
            elements: vec![Element { x: 7, low: Some(20.5), ..Default::default() }],
        },
        slides: vec![Slide { seconds: 7, screen: ScreenConfig { face: ScreenFace::Clock, ..Default::default() } }],
    };
    let device = DeviceConfig {
        name: Some("Under the desk".into()),
        parts: [("3".into(), "Front".into()), ("fan3".into(), "Front light".into())].into(),
        control: Some(false),
        options: [
            ("port1.fans".into(), OptionValue::Number(-3)),
            ("port1.type".into(), OptionValue::Choice("ll".into())),
            ("quiet".into(), OptionValue::Switch(true)),
            ("logo".into(), OptionValue::Color(Rgb::new(1, 2, 3))),
        ]
        .into(),
    };
    let lighting = LightingConfig {
        enabled: false,
        brightness: 60,
        zone_overrides: [
            ("cooler:1".into(), EffectSettings { kind: EffectKind::Rain, ..effect.clone() }),
            ("cooler:1/pump".into(), EffectSettings { kind: EffectKind::Temperature, ..effect.clone() }),
        ]
        .into(),
        effect,
    };
    let game = Scene {
        require_all: false,
        id: "game".into(),
        name: "Game".into(),
        profile_id: Some("render".into()),
        lighting: Some(LightingConfig { brightness: 35, ..lighting.clone() }),
        screen: Some(ScreenConfig { brightness: 45, ..screen.clone() }),
        screens: [("lcd:1".into(), ScreenConfig { brightness: 65, ..screen.clone() })].into(),
        options: [("mouse:1".into(), [("dpi".into(), OptionValue::Number(400))].into())].into(),
        cues: vec![
            Cue::Front("Some Game\\game.exe".into()),
            Cue::Running("obs64.exe".into()),
            Cue::Locked,
            Cue::Dark,
            Cue::Daily { from: 1380, until: 420 },
        ],
    };
    NoCueConfig {
        version: CONFIG_VERSION,
        cooling: CoolingConfig { active_profile_id: "night".into(), profiles: vec![night, render], critical_coolant: 52.5 },
        lighting,
        screens: [("lcd:1".into(), ScreenConfig { brightness: 55, ..screen.clone() })].into(),
        screen,
        devices: [("cooler:1".into(), device)].into(),
        general: GeneralConfig { fahrenheit: true },
        groups: vec![
            FanGroup { id: "front".into(), name: "Front".into(), radiator_of: None, fans: vec!["cooler:1/4".into(), "cooler:2/1".into()] },
            FanGroup { id: "top".into(), name: "Radiator".into(), radiator_of: Some("cooler:1".into()), fans: vec!["cooler:1/1".into()] },
        ],
        scenes: vec![Scene { id: "empty".into(), name: "Empty".into(), ..Default::default() }, game],
        scene: Chosen { id: Some("empty".into()), at: 1_800_000_000_000 },
    }
}

#[track_caller]
pub fn assert_safe(config: &NoCueConfig) {
    assert_eq!(config.version, CONFIG_VERSION);
    let cooling = &config.cooling;
    assert!((45.0..=55.0).contains(&cooling.critical_coolant));
    assert!(cooling.profiles.len() <= 50);
    let built_in: HashSet<_> = Catalog.built_in().iter().map(|p| p.id.clone()).collect();
    let own: HashSet<String> = cooling.profiles.iter().map(|p| p.id.chars().flat_map(char::to_lowercase).collect()).collect();
    assert!(own.len() == cooling.profiles.len() && own.is_disjoint(&built_in), "{own:?}");
    let active = &cooling.active_profile_id;
    assert!(built_in.contains(active) || cooling.profiles.iter().any(|p| p.id == *active), "{active}");
    for profile in &cooling.profiles {
        assert!(!profile.built_in);
        assert!((1..=64).contains(&profile.id.chars().count()) && (1..=60).contains(&profile.name.chars().count()), "{profile:?}");
        assert!(!profile.name.contains(char::is_control) && profile.name.trim() == profile.name);
        assert_rule(&profile.pump, 50);
        assert_rule(&profile.fans, 0);
        assert!(profile.overrides.len() <= 500);
        for (key, rule) in &profile.overrides {
            assert!(key.split_once('/').map_or(is_device(key), |(device, channel)| is_device(device) && is_device(channel)), "{key:?}");
            let is_index = (0..=255).any(|index: u8| index.to_string() == *key);
            assert!(is_index || key.parse::<f64>().is_err(), "{key:?} is a number, but not that of a channel");
            assert_rule(rule, 0);
        }
    }
    for lighting in config.scenes.iter().filter_map(|scene| scene.lighting.as_ref()).chain([&config.lighting]) {
        assert!(lighting.brightness <= 100 && lighting.zone_overrides.len() <= 500);
        assert!(lighting.zone_overrides.keys().all(|key| is_line(key, 401) && !key.starts_with('/') && !key.ends_with('/')));
        for effect in lighting.zone_overrides.values().chain([&lighting.effect]) {
            assert!((1..=8).contains(&effect.colors.len()) && effect.speed <= 100);
            assert!(effect.low.is_finite() && effect.high.is_finite() && effect.high > effect.low, "{effect:?}");
            assert!((1..=401).contains(&effect.sensor_id.chars().count()));
        }
    }
    for screens in config.scenes.iter().map(|scene| &scene.screens).chain([&config.screens]) {
        assert!(screens.len() <= 200 && screens.keys().all(|id| is_device(id)));
    }
    let of_scenes = || config.scenes.iter().flat_map(|scene| scene.screens.values().chain(&scene.screen));
    let whole = || config.screens.values().chain([&config.screen]).chain(of_scenes());
    assert!(
        whole().flat_map(|screen| &screen.slides).all(|slide| slide.screen.face != ScreenFace::Slides && slide.screen.slides.is_empty())
    );
    for screen in whole().chain(whole().flat_map(|screen| &screen.slides).map(|slide| &slide.screen)) {
        assert!(screen.slides.len() <= 20 && screen.overlay.len() <= 12 && screen.design.elements.len() <= 12);
        let words = screen.overlay.iter().chain(&screen.design.elements).filter_map(|element| element.text.as_ref());
        assert!(
            words.chain([&screen.design.name, &screen.design.author]).all(|words| words.is_empty() || is_line(words, 40)),
            "{screen:?}"
        );
        assert!(screen.brightness <= 100 && [0, 90, 180, 270].contains(&screen.rotation));
        assert!(!screen.primary_sensor_id.is_empty() && !screen.secondary_sensor_id.is_empty());
        assert!(screen.media_id.as_ref().is_none_or(|id| !id.is_empty() && !id.contains(['/', '\\', ':']) && !id.contains("..")));
    }
    assert!(config.devices.len() <= 200 && config.devices.keys().all(|id| is_device(id)));
    for device in config.devices.values() {
        assert!(*device != DeviceConfig::default(), "nothing is left of it");
        assert!(device.parts.len() <= 200 && device.parts.keys().all(|id| is_line(id, 200)), "{device:?}");
        assert!(device.name.iter().chain(device.parts.values()).all(|name| is_line(name, 60)), "{device:?}");
    }
    let for_a_while = config.scenes.iter().flat_map(|scene| scene.options.values());
    assert!(for_a_while.clone().all(|options| !options.is_empty()));
    for options in config.devices.values().map(|device| &device.options).chain(for_a_while) {
        assert!(options.len() <= 200 && options.keys().all(|id| is_line(id, 200)), "{options:?}");
        assert!(options.values().all(|value| !matches!(value, OptionValue::Choice(id) if !is_line(id, 200))), "{options:?}");
    }
    let groups: HashSet<String> = config.groups.iter().map(|group| group.id.chars().flat_map(char::to_lowercase).collect()).collect();
    assert!(groups.len() == config.groups.len() && groups.len() <= 50, "{groups:?}");
    let fans = || config.groups.iter().flat_map(|group| &group.fans);
    assert_eq!(fans().collect::<HashSet<_>>().len(), fans().count(), "no fan is in two groups");
    assert!(fans().all(|fan| fan.split_once('/').is_some_and(|(device, channel)| is_device(device) && is_device(channel))));
    for group in &config.groups {
        assert!(is_line(&group.id, 64) && is_line(&group.name, 60) && group.fans.len() <= 100, "{group:?}");
        assert!(group.radiator_of.iter().all(|device| is_device(device)), "{group:?}");
    }
    for profile in &cooling.profiles {
        assert!(profile.groups.len() <= 50 && profile.groups.keys().all(|id| is_line(id, 64)));
        profile.groups.values().chain(profile.of_groups.values()).for_each(|rule| assert_rule(rule, 0));
    }
    let ids: HashSet<String> = config.scenes.iter().map(|scene| scene.id.chars().flat_map(char::to_lowercase).collect()).collect();
    assert!(ids.len() == config.scenes.len() && ids.len() <= 50, "{ids:?}");
    assert!(config.scene.id.iter().all(|id| config.scenes.iter().any(|scene| scene.id == *id)), "{:?}", config.scene);
    for scene in &config.scenes {
        assert!(is_line(&scene.id, 64) && is_line(&scene.name, 60) && scene.cues.len() <= 50, "{scene:?}");
        let profile = scene.profile_id.as_ref();
        assert!(profile.is_none_or(|id| built_in.contains(id) || cooling.profiles.iter().any(|p| p.id == *id)), "{profile:?}");
        for (at, cue) in scene.cues.iter().enumerate() {
            assert!(!scene.cues[..at].contains(cue), "twice {cue:?}");
            match cue {
                Cue::Front(path) | Cue::Running(path) => assert!(is_line(path, 1000) && !path.contains(['/', '"']), "{path}"),
                Cue::Daily { from, until } => assert!(*from < 1440 && *until < 1440 && from != until, "{cue:?}"),
                Cue::Locked | Cue::Dark | Cue::Alert { .. } => {}
                Cue::Weekly { from, until, days } => {
                    assert!(*from < 1440 && *until < 1440 && from != until && (1..127).contains(days));
                }
                Cue::Sensor { id, threshold, .. } => {
                    assert!(is_line(id, 401) && !id.is_empty() && (-1000..=1_000_000).contains(threshold));
                }
            }
        }
    }
}

/// Something in it, not too long, and nothing that would break a line.
fn is_line(text: &str, longest: usize) -> bool {
    (1..=longest).contains(&text.chars().count()) && !text.contains(char::is_control) && text.trim() == text
}

fn is_device(id: &str) -> bool {
    is_line(id, 200) && !id.contains('/')
}

#[track_caller]
fn assert_rule(rule: &ChannelRule, lowest: u8) {
    assert!((lowest..=100).contains(&rule.fixed_percent) && (1..=401).contains(&rule.sensor_id.chars().count()), "{rule:?}");
    assert!(rule.points.len() <= MAX_POINTS && (rule.kind != RuleKind::Curve || !rule.points.is_empty()), "{rule:?}");
    if rule.kind == RuleKind::Rpm {
        assert!(rule.target_rpm.is_some_and(|rpm| nocue_core::config::FAN_RPM.contains(&rpm)), "{rule:?}");
    }
    assert!(rule.points.iter().all(|p| (0.0..=120.0).contains(&p.temperature) && (lowest..=100).contains(&p.percent)), "{rule:?}");
    assert!(rule.points.windows(2).all(|p| p[0].temperature < p[1].temperature && p[0].percent <= p[1].percent), "{rule:?}");
}

/// Fails when a value of `ours` is the default, down through all nested objects.
#[track_caller]
fn assert_nothing_is_default<T: Serialize + Default>(ours: &T, except: &str) {
    fn walk(path: &str, ours: &Value, usual: &Value, except: &str) {
        match (ours, usual) {
            (Value::Object(ours), Value::Object(usual)) if !usual.is_empty() => {
                let usual = |key: &str| usual.get(key).unwrap_or(&Value::Null);
                ours.iter().for_each(|(key, value)| walk(&format!("{path}/{key}"), value, usual(key), except));
            }
            _ => assert!(
                ours != usual || path.ends_with(except),
                "{path} has its default value, so the example would not show that it got lost"
            ),
        }
    }
    walk("", &serde_json::to_value(ours).unwrap(), &serde_json::to_value(T::default()).unwrap(), except);
}

#[test]
fn good_settings_come_through_unchanged() {
    let config = example();
    assert_safe(&config);
    assert_eq!(RULES.normalize(config.clone()), config);
    let json = RULES.to_json(&config);
    assert_eq!(json, serde_json::to_string(&config).unwrap());
    assert_eq!(parse(&json), config);
    assert_eq!(parse(&serde_json::to_string_pretty(&config).unwrap()), config);
}

/// If this fails after a change in Core, give the new setting a value in `example`. The test above then checks that it is read.
#[test]
fn the_example_leaves_no_setting_out() {
    let example = example();
    assert_nothing_is_default(&example, "/version");
    assert_nothing_is_default(&example.cooling.profiles[0], "/builtIn");
    assert_nothing_is_default(&example.cooling.profiles[0].overrides["2"], "none");
    assert_eq!(example.cooling.profiles[0].overrides["5"].kind, RuleKind::default());
    assert_nothing_is_default(&example.screens["lcd:1"], "none");
    assert_nothing_is_default(&example.devices["cooler:1"], "none");
    assert_nothing_is_default(&example.scenes[1], "none");
    assert_nothing_is_default(&example.groups[1], "none");
    assert_nothing_is_default(&example.scene, "none");
    // Those that are not written down when they are as usual would not be missed by the lines above.
    let ScreenConfig { framing, overlay, design, slides, .. } = example.screen;
    assert!(framing != Framing::default() && !overlay.is_empty() && design != Design::default() && !slides.is_empty());
    assert_nothing_is_default(&example.lighting.zone_overrides["cooler:1/pump"], "none");
}

#[test]
fn nothing_at_all_gives_the_defaults() {
    let defaults = NoCueConfig::default();
    assert_safe(&defaults);
    assert_eq!(RULES.normalize(defaults.clone()), defaults);
    for json in [
        "{}",
        r#"{"cooling":{},"lighting":{},"screen":{},"general":{}}"#,
        r#"{"cooling":{"profiles":[]},"other":[]}"#,
        r#"{"lighting":null,"screen":7,"general":[],"version":null}"#,
    ] {
        assert_eq!(parse(json), defaults, "{json}");
    }
}

#[test]
fn curves_are_sorted_never_fall_and_keep_their_hottest_point() {
    assert_eq!(clean_points(&[(50.0, 90), (30.0, 50), (40.0, 20)]), [(30.0, 50), (40.0, 50), (50.0, 90)]);
    assert_eq!(clean_points(&[(30.0, 20), (30.0, 60), (30.0, 40)]), [(30.0, 60)]);
    assert_eq!(clean_points(&[(0.0, 20), (-0.0, 60)]), [(0.0, 60)]);
    // Nothing usable is left, so full speed at every temperature.
    for points in [&[][..], &[(f64::INFINITY, 3)]] {
        assert!(clean_points(points).iter().all(|(_, percent)| *percent == 100));
    }
    // Each point stands for 312 or 313 of them: the coolest temperature with the highest speed.
    let many: Vec<_> = (0..5000_u16).map(|i| (20.0 + f64::from(i) * 0.01, (i / 50) as u8)).collect();
    let many = clean_points(&many);
    assert_eq!((many.len(), many[0], many[15].1), (MAX_POINTS, (20.0, 6), 99));
    assert!((many[15].0 - 66.87).abs() < 1e-9);
}

/// What is left of a curve is compared with what was drawn, at every point and halfway between them.
#[track_caller]
fn assert_never_slower(given: &[(f64, u8)], kept: &[CurvePoint], most: f64) {
    for temperature in telling_temperatures(given) {
        let (ours, wanted) = (f64::from(Catalog.evaluate(kept, temperature)), drawn(given, temperature));
        // Half a point is lost or won when the speed is rounded.
        assert!((-0.5 - 1e-9..=most).contains(&(ours - wanted)), "{ours}% for {wanted}% at {temperature} °C\n{given:?}\n{kept:?}");
    }
}

fn kept_of(given: &[(f64, u8)]) -> Vec<CurvePoint> {
    clean(with_fans(curve(ids::COOLANT, given))).profiles[0].fans.points.clone()
}

#[test]
fn shortening_a_long_curve_never_makes_it_slower() {
    let mut any = Any(7);
    for _ in 0..300 {
        let count = 17 + any.below(73);
        let given: Vec<_> = (0..count).map(|_| ((any.between(0.0, 70.0) * 10.0).round() / 10.0, any.below(101) as u8)).collect();
        let kept = kept_of(&given);
        assert!((2..=MAX_POINTS).contains(&kept.len()));
        assert_never_slower(&given, &kept, 100.0);
    }
}

/// From the review: a point outside of 0 to 120 °C was moved to the border together with its speed. A curve from -10 °C and 0% to 50 °C and
/// 100% means 67% at 30 °C, and it became 60%.
#[test]
fn a_curve_is_cut_where_it_crosses_0_and_120_degrees() {
    assert_eq!(clean_points(&[(-10.0, 0), (50.0, 100)]), [(0.0, 17), (50.0, 100)]);
    assert_eq!(clean_points(&[(20.0, 10), (140.0, 70), (160.0, 100)]), [(20.0, 10), (120.0, 60)]);
    assert_eq!(clean_points(&[(-30.0, 0), (150.0, 90)]), [(0.0, 15), (120.0, 75)]);
    assert_eq!(clean_points(&[(-5.0, 10), (0.0, 20), (120.0, 90), (130.0, 100)]), [(0.0, 20), (120.0, 90)]);
    // All on one side: outside its points a curve is flat.
    assert_eq!(clean_points(&[(-20.0, 30), (-10.0, 60)]), [(0.0, 60)]);
    assert_eq!(clean_points(&[(130.0, 30), (150.0, 60)]), [(120.0, 30)]);
    // Halfway along an enormous line, and one whose length is no number any more.
    assert_eq!(clean_points(&[(-1e300, 0), (1e300, 255)]), [(0.0, 50), (120.0, 50)]);
    assert_eq!(clean_points(&[(-1.7e308, 0), (1.7e308, 10)]), [(0.0, 100), (120.0, 100)]);

    let mut any = Any(13);
    for _ in 0..1000 {
        let given: Vec<_> = (0..=any.below(MAX_POINTS)).map(|_| (any.between(-60.0, 180.0).round(), any.percent())).collect();
        // Where it is cut, the speed is rounded up.
        assert_never_slower(&given, &kept_of(&given), 1.5);
    }
}

/// Settings from a file are refused for this. These come from another program, or from a mistake in the app.
#[test]
fn a_point_without_a_temperature_never_makes_a_curve_slower() {
    const LOST: f64 = f64::NAN;
    assert_eq!(clean_points(&[(30.0, 20), (LOST, 60), (50.0, 100)]), [(30.0, 60), (50.0, 100)]);
    assert_eq!(clean_points(&[(30.0, 20), (40.0, 50), (f64::INFINITY, 100)]), [(30.0, 20), (40.0, 100)]);
    assert_eq!(clean_points(&[(30.0, 20), (LOST, 40), (LOST, 60), (50.0, 100)]), [(30.0, 60), (50.0, 100)]);
    // Nothing comes before the first one, so it counts at the lowest temperature there is.
    assert_eq!(clean_points(&[(LOST, 30), (40.0, 20), (50.0, 100)]), [(40.0, 30), (50.0, 100)]);
    // In a list that is not sorted, its place says nothing.
    assert_eq!(clean_points(&[(50.0, 90), (LOST, 60), (40.0, 20), (30.0, 10)]), [(30.0, 60), (40.0, 60), (50.0, 90)]);

    let mut any = Any(17);
    for _ in 0..1000 {
        let mut given: Vec<_> =
            (0..2 + any.below(MAX_POINTS - 1)).map(|_| (any.between(0.0, 120.0).round(), any.below(101) as u8)).collect();
        given.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut damaged = given.clone();
        for _ in 0..=any.below(3) {
            let at = any.below(damaged.len());
            damaged[at].0 = any.one(&[f64::NAN, f64::INFINITY, f64::NEG_INFINITY]);
        }
        assert_never_slower(&given, &kept_of(&damaged), 100.0);
    }
}

/// From the safety review: fifteen points at 0% and then a knee to 100%. Shortening used to drop the knee, which left the fans at 1%.
#[test]
fn shortening_keeps_the_knee_of_a_curve() {
    let points: Vec<_> = (20..35).map(|t| (f64::from(t), 0)).chain([(35.0, 100), (120.0, 100)]).collect();
    let kept = clean(with_fans(curve(ids::COOLANT, &points))).profiles[0].fans.points.clone();
    assert_eq!((kept.len(), Catalog.evaluate(&kept, 35.0)), (MAX_POINTS, 100));
}

/// From the safety review: the same settings gave 0% when they came from the app and 100% when they came from the disk.
#[test]
fn a_point_without_a_speed_is_full_speed_wherever_it_comes_from() {
    let json = r#"{"activeProfileId":"a","criticalCoolant":60,"profiles":[{"id":"a","name":"a","fans":{"kind":"curve","points":[{"temperature":50}]}}]}"#;
    let from_app = clean(serde_json::from_str(json).unwrap());
    let from_disk = parse(&format!(r#"{{"cooling":{json}}}"#)).cooling;
    assert_eq!(from_app, from_disk);
    assert_eq!(from_disk.profiles[0].fans.points, [CurvePoint::new(50.0, 100)]);
}

#[test]
fn the_pump_is_kept_at_50_percent_or_more_and_fans_may_stop() {
    let cooling = clean(with(fixed(0), curve(ids::COOLANT, &[(20.0, 10), (50.0, 90)]), &[]));
    assert_eq!(cooling.profiles[0].fans.fixed_percent, 0);
    assert_eq!(cooling.profiles[0].pump.points, [CurvePoint::new(20.0, 50), CurvePoint::new(50.0, 90)]);
    let config = parse(r#"{"cooling":{"profiles":[{"id":"p","pump":{"fixedPercent":3},"fans":{"fixedPercent":0}}]}}"#);
    assert_eq!((config.cooling.profiles[0].pump.fixed_percent, config.cooling.profiles[0].fans.fixed_percent), (50, 0));
}

#[test]
fn ids_are_unique_and_the_built_in_ones_are_taken() {
    let own = |id: &str, built_in| CoolingProfile { id: id.into(), name: "x".into(), built_in, ..Default::default() };
    let ids = ["a", "A", "quiet", "Balanced", "", " ", "a"].map(|id| own(id, false));
    let profiles = ids.into_iter().chain([own("max", true), own("own", true)]).collect();
    let cooling = clean(CoolingConfig { active_profile_id: "a".into(), profiles, ..Default::default() });
    let ids: Vec<_> = cooling.profiles.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["a", "A-2", "quiet-2", "Balanced-2", "profile", "profile-2", "a-3", "own"]);
    assert_eq!(cooling.active_profile_id, "a");
    assert!(cooling.profiles.iter().all(|p| !p.built_in));
}

/// An id that is free belongs to the profile that has it, wherever that one is in the list.
#[test]
fn a_new_id_is_never_that_of_another_profile() {
    let ids = |ids: &[&str]| {
        let profiles = ids.iter().map(|id| CoolingProfile { id: (*id).into(), ..Default::default() }).collect();
        clean(CoolingConfig { profiles, ..Default::default() }).profiles.into_iter().map(|p| p.id).collect::<Vec<_>>()
    };
    assert_eq!(ids(&["a", "A", "a-2"]), ["a", "A-3", "a-2"]);
    assert_eq!(ids(&["quiet", "quiet-2", "", "profile"]), ["quiet-3", "quiet-2", "profile-2", "profile"]);
    // Upper and lower case letter by letter: a sigma at the end of a word is still a sigma.
    assert_eq!(ids(&["ΟΣ", "Οσ", "οσ-2"]), ["ΟΣ", "Οσ-3", "οσ-2"]);
    let long = "x".repeat(64);
    assert_eq!(ids(&[&format!("{long}1"), &format!("{long}2")]), [long, format!("{}-2", "x".repeat(56))]);
}

#[test]
fn the_active_profile_always_exists() {
    for (asked, expected) in
        [("mine", "mine"), ("MINE", "mine"), (" mine\0", "mine"), ("Max", "max"), ("gone", "balanced"), ("", "balanced"), (" ", "balanced")]
    {
        let own = |id: &str| CoolingProfile { id: id.into(), name: "m".into(), ..Default::default() };
        let config = CoolingConfig { active_profile_id: asked.into(), profiles: vec![own("mine"), own("")], ..Default::default() };
        assert_eq!(clean(config).active_profile_id, expected, "{asked}");
    }
}

/// Profiles with these ids, each with a fan speed of its own to tell them apart: its place in the list, counted from 1.
fn numbered(active: &str, ids: &[String]) -> CoolingConfig {
    let profile = |(i, id): (usize, &String)| CoolingProfile { id: id.clone(), fans: fixed(i as u8 + 1), ..Default::default() };
    CoolingConfig { active_profile_id: active.into(), profiles: ids.iter().enumerate().map(profile).collect(), ..Default::default() }
}

/// From the review: cleaning could rename, cut or drop the active profile, and then another one ran without a word.
#[test]
fn the_active_profile_stays_the_active_one() {
    let long = "x".repeat(64);
    let list = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    let sixty: Vec<_> = (0..60).map(|i| format!("p{i}")).collect();
    let cases = [
        ("quiet", list(&["quiet"]), 1, "quiet-2"),
        ("a-2", list(&["a", "A", "a-2"]), 3, "a-2"),
        // Both are there, so this one is meant and not the first.
        ("A", list(&["a", "A"]), 2, "A-2"),
        (&format!("{long}2"), list(&[&format!("{long}1"), &format!("{long}2")]), 2, &format!("{}-2", "x".repeat(56))),
        (&format!("{}2", "X".repeat(64)), list(&[&format!("{long}1"), &format!("{long}2")]), 2, &format!("{}-2", "x".repeat(56))),
        ("Οσ", list(&["ΟΣ", "Οσ"]), 2, "Οσ-2"),
        ("οσ", list(&["ΟΣ"]), 1, "ΟΣ"),
        // Beyond the limit of 50.
        ("p50", sixty.clone(), 51, "p50"),
        ("P59", sixty.clone(), 60, "p59"),
        ("p49", sixty.clone(), 50, "p49"),
        ("p7", sixty, 8, "p7"),
    ];
    for (active, ids, number, id) in cases {
        let given = numbered(active, &ids);
        assert_eq!(Catalog.resolve(&given).fans.fixed_percent, number, "{active}: the test itself");
        let kept = clean(given);
        assert_eq!((Catalog.resolve(&kept).fans.fixed_percent, kept.active_profile_id.as_str()), (number, id));
        assert_eq!(kept.profiles.len(), ids.len().min(50));
        assert!(kept.profiles[..kept.profiles.len() - 1].iter().map(|p| usize::from(p.fans.fixed_percent)).eq(1..kept.profiles.len()));
        assert_eq!(clean(kept.clone()), kept);
    }
}

#[test]
fn the_active_profile_stays_the_active_one_for_any_ids() {
    let long = "x".repeat(64);
    let ids = ["a", "A", " a", "a-2", "A-2", "a-3", "b", "quiet", "Quiet", "quiet-2", "MAX", "", " ", "\0", "ΟΣ", "Οσ", "ος", "profile"];
    let ids: Vec<_> = ids.into_iter().map(str::to_owned).chain([format!("{long}1"), format!("{long}2"), "gone".into()]).collect();
    let mut any = Any(23);
    for _ in 0..3000 {
        let most = if any.chance(0.2) { 90 } else { 9 };
        let count = any.below(most);
        let rows: Vec<_> = (0..count).map(|_| any.one(&ids)).collect();
        let given = numbered(&any.one(&ids), &rows);
        let (kept, wanted) = (clean(given.clone()), Catalog.resolve(&given));
        let runs = Catalog.resolve(&kept);
        assert_eq!((runs.fans, runs.pump), (wanted.fans, wanted.pump), "{:?} of {rows:?}", given.active_profile_id);
        assert_safe(&NoCueConfig { cooling: kept.clone(), ..Default::default() });
        assert_eq!(clean(kept.clone()), kept);
    }
}

/// A copy of a built-in profile is no profile of the user, so it takes no room and is not looked at.
#[test]
fn copies_of_built_in_profiles_do_not_count() {
    let copies = Catalog.built_in().iter().cycle().take(100).cloned();
    let own = CoolingProfile { id: "own".into(), name: "Own".into(), ..Default::default() };
    for (active, expected) in [("max", "max"), ("own", "own")] {
        let profiles = copies.clone().chain([own.clone()]).collect();
        let kept = clean(CoolingConfig { active_profile_id: active.into(), profiles, ..Default::default() });
        assert_eq!((kept.active_profile_id.as_str(), &kept.profiles), (expected, &vec![own.clone()]));
    }
}

#[test]
fn lists_and_names_have_limits() {
    let own = |i: u32| CoolingProfile {
        id: format!("p{i}"),
        name: format!("{}\u{1F600}{}", "n".repeat(59), "x".repeat(5000)),
        overrides: (0..600).map(|i| (format!("d{}/{}", i / 200, i % 200), fixed(20))).collect(),
        ..Default::default()
    };
    let long = |i: usize| format!("{i:03}{}", "\u{591C}".repeat(197));
    let device = DeviceConfig {
        name: Some("n".repeat(500)),
        parts: (0..300).map(|i| (long(i), "n".repeat(500))).collect(),
        control: None,
        options: (0..300).map(|i| (long(i), OptionValue::Choice(long(i)))).collect(),
    };
    let config = RULES.normalize(NoCueConfig {
        cooling: CoolingConfig { profiles: (0..80).map(own).collect(), ..Default::default() },
        lighting: LightingConfig {
            effect: EffectSettings { colors: vec![Rgb::WHITE; 5000], ..Default::default() },
            zone_overrides: (0..5000).map(|i| (format!("d/{i}"), EffectSettings::default())).collect(),
            ..Default::default()
        },
        screens: (0..300).map(|i| (long(i), ScreenConfig::default())).collect(),
        devices: (0..300).map(|i| (long(i), device.clone())).collect(),
        ..Default::default()
    });
    assert_safe(&config);
    assert_eq!((config.cooling.profiles.len(), config.cooling.profiles[0].overrides.len()), (50, 500));
    assert_eq!((config.screens.len(), config.devices.len()), (200, 200));
    let device = &config.devices[&long(0)];
    assert_eq!((device.name.as_ref().map(String::len), device.parts.len(), device.options.len()), (Some(60), 200, 200));
    assert_eq!((device.parts[&long(199)].len(), &device.options[&long(199)]), (60, &OptionValue::Choice(long(199))));
    // The smiley is one character, and the sixtieth.
    assert_eq!(config.cooling.profiles[0].name, format!("{}\u{1F600}", "n".repeat(59)));
    assert_eq!((config.lighting.effect.colors.len(), config.lighting.zone_overrides.len()), (8, 500));
}

/// Half an id would belong to nothing, or to something else.
#[test]
fn what_belongs_to_no_device_is_dropped_and_never_cut() {
    let ids = ["hub:ONE", "", " hub:ONE", "a/b", "/", "a\nb", &"d".repeat(200), &"d".repeat(201)];
    let kept = |keys: Vec<&String>| keys.into_iter().cloned().collect::<Vec<_>>();
    let good = ["d".repeat(200), "hub:ONE".to_owned()];
    let device = |name: &str| DeviceConfig { name: Some(name.into()), ..Default::default() };
    let config = RULES.normalize(NoCueConfig {
        screens: ids.iter().map(|id| ((*id).to_owned(), ScreenConfig::default())).collect(),
        devices: ids.iter().map(|id| ((*id).to_owned(), device("Name"))).collect(),
        ..Default::default()
    });
    assert_eq!((kept(config.screens.keys().collect()), kept(config.devices.keys().collect())), (good.to_vec(), good.to_vec()));

    let zones = |key: &str| {
        let lighting = LightingConfig { zone_overrides: [(key.into(), EffectSettings::default())].into(), ..Default::default() };
        RULES.normalize(NoCueConfig { lighting, ..Default::default() }).lighting.zone_overrides.len()
    };
    assert_eq!(["hub:ONE", "hub:ONE/fan1", "hub:ONE/a/b"].map(zones), [1, 1, 1]);
    // Room for a long id on both sides of the slash.
    let long = |zone: usize| format!("{}/{}", "d".repeat(200), "z".repeat(zone));
    assert_eq!(zones(&long(200)), 1);
    assert_eq!(["", "/", "/fan1", "hub:ONE/", " hub:ONE/fan1", "a\0/b", &long(201)].map(zones), [0; 7]);

    let rules = |key: &str| clean(with(fixed(30), fixed(60), &[]).with_override(key)).profiles[0].overrides.len();
    assert_eq!(["0", "255", "hub:ONE", "hub:ONE/0", "hub:ONE/SERIAL"].map(rules), [1; 5]);
    for odd in ["", "256", "007", "-1", "+1", "1.0", "hub:ONE/", "/1", "a/b/1", " 1", "a\t/1", "hub:ONE/ 1"] {
        assert_eq!(rules(odd), 0, "{odd:?}");
    }
}

trait WithOverride {
    fn with_override(self, key: &str) -> Self;
}

impl WithOverride for CoolingConfig {
    fn with_override(mut self, key: &str) -> Self {
        self.profiles[0].overrides.insert(key.into(), fixed(20));
        self
    }
}

/// The engine cannot know which options and parts there are, so whatever has a sane size stays.
#[test]
fn a_device_keeps_what_the_user_has_set_and_forgets_what_is_empty() {
    let clean = |device: DeviceConfig| {
        let config = RULES.normalize(NoCueConfig { devices: [("hub:ONE".into(), device)].into(), ..Default::default() });
        config.devices.get("hub:ONE").cloned()
    };
    let device = DeviceConfig {
        name: Some("  My \n hub ".into()),
        parts: [("3", " Front "), ("4", " "), ("", "Nothing"), ("fan 3", "Left")].map(|(id, name)| (id.into(), name.into())).into(),
        control: None,
        options: [
            ("a".into(), OptionValue::Number(i32::MIN)),
            ("b".into(), OptionValue::Choice(String::new())),
            ("c".into(), OptionValue::Choice("x".into())),
            (" d".into(), OptionValue::Switch(true)),
            ("e".into(), OptionValue::Choice("x".repeat(201))),
        ]
        .into(),
    };
    let expected = DeviceConfig {
        name: Some("My  hub".into()),
        parts: [("3".into(), "Front".into()), ("fan 3".into(), "Left".into())].into(),
        control: None,
        options: [("a".into(), OptionValue::Number(i32::MIN)), ("c".into(), OptionValue::Choice("x".into()))].into(),
    };
    assert_eq!(clean(device), Some(expected.clone()));
    assert_eq!(clean(expected.clone()), Some(expected));
    for empty in [DeviceConfig::default(), DeviceConfig { name: Some(" ".into()), ..Default::default() }] {
        assert_eq!(clean(empty), None);
    }
    for control in [Some(true), Some(false)] {
        let device = DeviceConfig { control, ..Default::default() };
        assert_eq!(clean(device.clone()), Some(device));
    }
}

/// Taking a cooler that the user has forbidden is no better than another fan speed.
/// Also without the reader, which has the same limits: the app sends settings that were never a text.
#[test]
fn there_are_at_most_50_scenes_with_50_cues_each() {
    let cues: Vec<_> = (0..60).map(|i| Cue::Front(format!("{i}.exe"))).collect();
    let scenes = (0..60).map(|i| Scene { id: format!("s{i}"), cues: cues.clone(), ..Default::default() }).collect();
    let config = RULES.normalize(NoCueConfig { scenes, scene: Chosen { id: Some("s55".into()), at: 1 }, ..Default::default() });
    assert_eq!((config.scenes.len(), config.scenes[49].id.as_str()), (50, "s49"));
    assert_eq!(config.scenes[0].cues, cues[..50]);
    // One that has no place cannot be the chosen one.
    assert_eq!(config.scene, Chosen { id: None, at: 1 });
}

/// Of two groups with one id the second gets another one. Without its rule its fans would run by another one, and nobody would know why.
#[test]
fn the_rule_of_a_group_goes_with_it_when_its_id_changes() {
    let group = |id: &str, fan: &str| FanGroup { id: id.into(), fans: vec![fan.into()], ..Default::default() };
    let rules = [("Front", 20), ("front", 30), ("BACK", 40), ("gone", 50)].map(|(id, percent)| (id.to_owned(), fixed(percent)));
    let config = RULES.normalize(NoCueConfig {
        cooling: CoolingConfig {
            profiles: vec![CoolingProfile { id: "p".into(), groups: rules.into(), ..Default::default() }],
            ..Default::default()
        },
        groups: vec![group("Front", "hub:1/1"), group("front", "hub:1/2"), group("Back", "hub:1/3")],
        ..Default::default()
    });
    let kept: Vec<_> = config.cooling.profiles[0].groups.iter().map(|(id, rule)| (id.as_str(), rule.fixed_percent)).collect();
    assert_eq!(kept, [("Back", 40), ("Front", 20), ("front-2", 30)]);
    let of_fans = config.with_group_rules().cooling.profiles.remove(0).of_groups;
    assert_eq!(["hub:1/1", "hub:1/2", "hub:1/3"].map(|fan| of_fans[fan].fixed_percent), [20, 30, 40]);
}

#[test]
fn a_fan_is_in_one_group_and_a_damaged_group_is_refused() {
    let group =
        |id: &str, fans: &[&str]| FanGroup { id: id.into(), fans: fans.iter().map(|fan| fan.to_string()).collect(), ..Default::default() };
    let config = RULES.normalize(NoCueConfig {
        groups: vec![
            FanGroup { radiator_of: Some("a/b".into()), ..group("Front", &["hub:1/1", "hub:1/1", "3", "hub:1", "/1", "hub:1/2"]) },
            group("front", &["hub:1/2", "hub:1/3"]),
        ],
        ..Default::default()
    });
    assert_safe(&config);
    let kept: Vec<_> = config.groups.iter().map(|group| (group.id.as_str(), group.name.as_str(), group.fans.join(" "))).collect();
    assert_eq!(kept, [("Front", "Unnamed group", "hub:1/1 hub:1/2".into()), ("front-2", "Unnamed group", "hub:1/3".into())]);
    assert_eq!(config.groups[0].radiator_of, None);
    for damaged in [r#"[7]"#, r#"[{"id":[]}]"#, r#"[{"fans":"x"}]"#, r#"[{"fans":[7]}]"#] {
        assert!(RULES.parse(&format!(r#"{{"groups":{damaged}}}"#)).is_err(), "{damaged}");
    }
}

#[test]
fn a_scene_keeps_only_what_there_is() {
    let scene = |id: &str, name: &str, profile: &str| Scene {
        id: id.into(),
        name: name.into(),
        profile_id: Some(profile.into()),
        ..Default::default()
    };
    let cues = [
        Cue::Front(" \"C:/Games/Game.exe\" ".into()),
        Cue::Front(r"C:\Games\Game.exe".into()),
        Cue::Running(r"C:\Games\Game.exe".into()),
        Cue::Front("\\/ ".into()),
        Cue::Running("x".repeat(1001)),
        Cue::Daily { from: 1440 + 60, until: 1440 },
        Cue::Daily { from: 5, until: 1440 + 5 },
        Cue::Locked,
        Cue::Locked,
    ];
    let config = RULES.normalize(NoCueConfig {
        cooling: CoolingConfig { profiles: vec![CoolingProfile { id: "Mine".into(), ..Default::default() }], ..Default::default() },
        scenes: vec![
            Scene { cues: cues.into(), ..scene("", " ", " mine") },
            scene("Night", "Night\n", "QUIET"),
            scene("night", "Another", "gone"),
            Scene { options: [("mouse".into(), [("a/b".into(), OptionValue::Number(1))].into())].into(), ..Default::default() },
        ],
        scene: Chosen { id: Some("NIGHT".into()), at: 7 },
        ..Default::default()
    });
    assert_safe(&config);
    let kept: Vec<_> = config.scenes.iter().map(|scene| (scene.id.as_str(), scene.name.as_str(), scene.profile_id.as_deref())).collect();
    let unnamed = "Unnamed scene";
    let wanted =
        [("scene", unnamed, Some("Mine")), ("Night", "Night", Some("quiet")), ("night-2", "Another", None), ("scene-2", unnamed, None)];
    assert_eq!(kept, wanted);
    let path = || r"C:\Games\Game.exe".to_string();
    assert_eq!(config.scenes[0].cues, [Cue::Front(path()), Cue::Running(path()), Cue::Daily { from: 60, until: 0 }, Cue::Locked]);
    assert!(config.scenes[3].options.is_empty());
    assert_eq!(config.scene, Chosen { id: Some("Night".into()), at: 7 }, "the one that fits best");
    // One that is gone leaves everything as usual, and the moment of the choice counts all the same.
    let config = RULES.normalize(NoCueConfig { scene: Chosen { id: Some("x".into()), at: 7 }, ..config });
    assert_eq!(config.scene, Chosen { id: None, at: 7 });
}

/// Two that have the same id get different ones. Whoever pointed at the second of them still does.
#[test]
fn a_scene_keeps_its_profile_and_the_chosen_one_stays_chosen_when_ids_change() {
    let profile = |id: &str, name: &str| CoolingProfile { id: id.into(), name: name.into(), ..Default::default() };
    let scene = |id: &str, profile: &str| Scene { id: id.into(), profile_id: Some(profile.into()), ..Default::default() };
    let config = RULES.normalize(NoCueConfig {
        cooling: CoolingConfig {
            active_profile_id: "quiet".into(),
            profiles: vec![profile("Own", "First"), profile("own", "Second"), profile("quiet", "My quiet one")],
            ..Default::default()
        },
        scenes: vec![scene("Night", "own"), scene("night", "quiet"), scene("max", "max")],
        scene: Chosen { id: Some("night".into()), at: 1 },
        ..Default::default()
    });
    let name = |id: &str| config.cooling.profiles.iter().find(|p| p.id == id).map_or("built in", |p| p.name.as_str());
    let names: Vec<_> = config.scenes.iter().map(|scene| name(scene.profile_id.as_ref().unwrap())).collect();
    assert_eq!(names, ["Second", "My quiet one", "built in"]);
    assert_eq!(name(&config.cooling.active_profile_id), "My quiet one");
    assert_eq!(config.scene.id.as_deref(), Some("night-2"));
}

/// Copied out of a shortcut, where more can follow. No path can have quotes in it.
#[test]
fn a_program_can_be_copied_with_everything_around_it() {
    for (given, kept) in [
        (r#""C:\Program Files\Game\game.exe" -windowed "a b""#, r"C:\Program Files\Game\game.exe"),
        (r#" "game.exe" "#, "game.exe"),
        (r#"game.exe" -x"#, "game.exe"),
    ] {
        let scene = Scene { cues: vec![Cue::Front(given.into())], ..Default::default() };
        let config = RULES.normalize(NoCueConfig { scenes: vec![scene], ..Default::default() });
        assert_eq!(config.scenes[0].cues, [Cue::Front(kept.into())], "{given}");
    }
}

#[test]
fn a_scene_never_drops_just_one_required_condition() {
    let read = |cue: &str| parse(&format!(r#"{{"scenes":[{{"id":"both","requireAll":true,"cues":["locked",{cue}]}}]}}"#));
    for invalid in
        [r#"{"unknown":true}"#, r#"{"weekly":{"from":100,"until":200,"days":0}}"#, r#"{"sensor":{"id":"","above":true,"threshold":10}}"#]
    {
        assert!(read(invalid).scenes[0].cues.is_empty());
    }
    let kept = read(r#"{"sensor":{"id":"hub/coolant","above":true,"threshold":42,"margin":1}}"#);
    assert!(kept.scenes[0].require_all);
    assert_eq!(kept.scenes[0].cues.len(), 2);
    assert_eq!(parse(&serde_json::to_string(&kept).unwrap()), kept);
}

#[test]
fn a_damaged_scene_costs_only_itself_unless_it_is_about_cooling() {
    let scenes = |text: &str| parse(&format!(r#"{{"cooling":{{"activeProfileId":"quiet"}},"scenes":{text}}}"#)).scenes;
    let read = scenes(
        r#"[{"id":"a","lighting":7,"screen":null,"cues":["locked",{"front":7},"never",{"daily":{"from":1,"until":2}}],
            "options":{"mouse":{"dpi":{"number":400},"x":{"number":"y"}},"other":7}},{"name":"B","profileId":null}]"#,
    );
    let [a, b] = &read[..] else { panic!("{read:?}") };
    assert_eq!((&a.lighting, &a.screen, &a.cues), (&None, &None, &vec![Cue::Locked, Cue::Daily { from: 1, until: 2 }]));
    assert_eq!(a.options, [("mouse".into(), [("dpi".into(), OptionValue::Number(400))].into())].into());
    assert_eq!((b.name.as_str(), &b.profile_id), ("B", &None));
    let many = format!("[{}]", vec!["{}"; 100_000].join(","));
    assert_eq!(scenes(&many).len(), 50);
    // Which profile is to run, and when, is as much about cooling as the profiles themselves, and so is the scene that was chosen by hand.
    for damaged in [
        r#""scenes":7"#,
        r#""scenes":{}"#,
        r#""scenes":[{"profileId":"max","cues":["never"]}]"#,
        r#""scenes":[{"profileId":"max","cues":7}]"#,
        r#""scenes":[{"profileId":"max","requireAll":"yes","cues":["locked"]}]"#,
        r#""scenes":[{"profileId":"max","id":7}]"#,
        r#""scenes":[{"profileId":7}]"#,
        r#""scenes":[{"profileId":[]}]"#,
        r#""scenes":[7]"#,
        r#""scene":{"id":7}"#,
        r#""scene":{"id":"a","at":"now"}"#,
        r#""scene":7"#,
    ] {
        let problem = RULES.parse(&format!("{{\n\n{damaged}}}")).expect_err(damaged);
        assert!(problem.contains("near line 3"), "{problem}");
    }
    assert!(RULES.parse(r#"{"scenes":[{"profileId":"max","cues":["locked"],"lighting":7}],"scene":{"id":null}}"#).is_ok());
}

#[test]
fn a_damaged_answer_to_whether_a_cooler_may_be_controlled_is_refused() {
    let read = |devices: &str| RULES.parse(&format!("{{\"general\":{{}},\n\"devices\":{devices}}}")).map(|config| config.devices);
    let control = |id: &str, control| (id.to_owned(), DeviceConfig { control: Some(control), ..Default::default() });
    let good = r#"{"hub:A":{"control":false},"hub:B":{"control":true},"hub:C":{"control":null},"hub:D":{}}"#;
    assert_eq!(read(good), Ok([control("hub:A", false), control("hub:B", true)].into()));
    // Whatever else is damaged there costs only itself.
    let rest = r#"{"hub:A":{"control":false,"name":7,"parts":[],"options":{"x":1},"later":{}},"a/b":{"control":true}}"#;
    assert_eq!(read(rest), Ok([control("hub:A", false)].into()));
    for bad in [r#""no""#, "0", "[]", "{}", "1e999"] {
        let problem = read(&good.replace("false", bad)).unwrap_err();
        assert!(problem.starts_with("The settings are damaged near line 2 "), "{bad}: {problem}");
    }
    for bad in ["7", "null", "[]", r#"{"hub:A":7}"#, r#"{"hub:A":null}"#, r#"{"hub:A":{"control":false,"\ud800":1}}"#, r#"{"\ud800":{}}"#] {
        assert!(read(bad).is_err(), "{bad}");
    }
}

/// How rules for single fans were called when noCUE knew only one controller.
#[test]
fn rules_for_single_fans_from_older_settings_still_count() {
    let read = |rules: &str| parse(&format!(r#"{{"cooling":{{"profiles":[{{"id":"p",{rules}}}]}}}}"#)).cooling.profiles.remove(0).overrides;
    let expected = [("2".to_owned(), fixed(30)), ("5".to_owned(), fixed(40))].into();
    assert_eq!(read(r#""fanOverrides":{"2":{"fixedPercent":30},"5":{"fixedPercent":40}}"#), expected);
    assert_eq!(read(r#""overrides":{"2":{"fixedPercent":30},"5":{"fixedPercent":40}}"#), expected);
    // Nobody writes both. If they are there, the new one counts, and nothing of the other is lost.
    assert_eq!(read(r#""overrides":{"2":{"fixedPercent":30}},"fanOverrides":{"2":{"fixedPercent":99},"5":{"fixedPercent":40}}"#), expected);
    assert!(!RULES.to_json(&example()).contains("fanOverrides"));
}

#[test]
fn names_are_one_clean_line() {
    let name = |name: &str| {
        let profile = CoolingProfile { id: "a".into(), name: name.into(), ..Default::default() };
        clean(CoolingConfig { profiles: vec![profile], ..Default::default() }).profiles.remove(0).name
    };
    assert_eq!(name("  Quiet \r\n\tnight\0 "), "Quiet night");
    assert_eq!(name("Nächte 夜 \u{1F319}"), "Nächte 夜 \u{1F319}");
    assert_eq!(name("a\u{2028}b\u{2029}c"), "abc");
    assert_eq!(name(&format!("{} end", "n".repeat(59))), "n".repeat(59));
    assert_eq!(name("\u{7} \n"), "Unnamed profile");
    assert_eq!(name(""), "Unnamed profile");
}

/// A letter can have four bytes. The id of a sensor begins with that of its device, so it needs more room than one of a profile.
#[test]
fn ids_are_cut_after_64_letters_and_those_of_sensors_after_401() {
    let night = |count| "\u{591C}".repeat(count);
    let kept = |id: String| {
        let profile = CoolingProfile { id: id.clone(), fans: curve(&id, &[(30.0, 10), (50.0, 100)]), ..Default::default() };
        let profile = clean(CoolingConfig { profiles: vec![profile], ..Default::default() }).profiles.remove(0);
        (profile.id, profile.fans.sensor_id)
    };
    assert_eq!(kept(night(64)), (night(64), night(64)));
    assert_eq!(kept(night(401)), (night(64), night(401)));
    assert_eq!(kept(night(402)), (night(64), night(401)));
}

#[test]
fn rotation_is_a_quarter_turn() {
    for (asked, used) in [(0, 0), (90, 90), (270, 270), (360, 0), (450, 90), (45, 0), (u16::MAX, 0)] {
        let screen = ScreenConfig { rotation: asked, ..Default::default() };
        assert_eq!(RULES.normalize(NoCueConfig { screen, ..Default::default() }).screen.rotation, used, "{asked}");
    }
    // Only a text can hold these.
    for (asked, used) in [("-90", 270), ("450", 90), ("90.0", 90), ("89.7", 90), ("-1", 0), ("1e999", 0), ("\"90\"", 0)] {
        assert_eq!(parse(&format!(r#"{{"screen":{{"rotation":{asked}}}}}"#)).screen.rotation, used, "{asked}");
    }
}

#[test]
fn only_ids_of_the_library_are_kept() {
    let kept = |id: &str| {
        let screen = ScreenConfig { media_id: Some(id.into()), ..Default::default() };
        RULES.normalize(NoCueConfig { screen, ..Default::default() }).screen.media_id.as_deref() == Some(id)
    };
    assert!(kept("0f8fad5bd9cb469fa16570867728950e"));
    for id in [
        "..",
        "..\\..\\x",
        "a/b",
        "C:x",
        ".x",
        "",
        "a b",
        "cat_2.gif",
        "0F8FAD5BD9CB469FA16570867728950E",
        &"é".repeat(16),
        &"a".repeat(33),
    ] {
        assert!(!kept(id), "{id}");
    }
}

#[test]
fn the_temperature_range_of_an_effect_is_always_usable() {
    let range = |low, high| {
        let effect = EffectSettings { low, high, ..Default::default() };
        let lighting = LightingConfig { effect, ..Default::default() };
        let effect = RULES.normalize(NoCueConfig { lighting, ..Default::default() }).lighting.effect;
        (effect.low, effect.high)
    };
    assert_eq!(range(50.0, 30.0), (30.0, 50.0));
    assert_eq!(range(40.0, 40.0), (40.0, 41.0));
    assert_eq!(range(f64::NAN, f64::NEG_INFINITY), (30.0, 50.0));
    assert_eq!(range(-1e300, 1e300), (0.0, 10_000.0));
}

#[test]
fn one_bad_value_does_not_cost_the_rest() {
    let config = parse(
        r##"
        // written by hand, and it's a "note"
        {
          "version": 1,
          "cooling": {
            "activeProfileId": "night", "criticalCoolant": 60, /* a note
                                                                  on two lines, with "quotes" */
            "profiles": [
              { "id": "night", "name": "Night // really", "colour": "blue",
                "fans": { "kind": "curve", "points": [ { "temperature": 30.5, "percent": 23 }, { "temperature": 50 } ] },
                "pump": { "fixedPercent": 55 },
                "fanOverrides": { "2": { "fixedPercent": 45 }, } },
              { "name": "No id" },
            ],
          },
          "lighting": { "brightness": 70, "effect": { "kind": "sparkle", "colors": [ "#FF0000", "red", 5, "#00FF00" ], "speed": 40 },
            "zoneOverrides": { "a/pump": { "kind": "RainbowWave" }, "a/fan1": "rain" } },
          "screen": { "face": "hologram", "rotation": 180, "accent": "#12", "clock24Hour": "yes", "mediaId": "0123456789abcdef0123456789abcdef", "primarySensorId": "\ud800" },
          "screens": { "lcd:A": { "brightness": 30, "face": 7 }, "lcd:B": [], "a/b": {} },
          "devices": { "hub:A": { "name": 7, "parts": { "3": "Front", "4": null }, "options": { "fans": { "number": 3 }, "on": { "switch": true },
                       "a": { "number": 1.5 }, "b": { "dial": 1 }, "c": 3, "d": { "number": 99999999999 } } }, "hub:C": {} },
          "general": { "fahrenheit": true }
        }
        "##,
    );
    assert_safe(&config);
    let (cooling, lighting, screen) = (&config.cooling, &config.lighting, &config.screen);
    assert_eq!((cooling.active_profile_id.as_str(), cooling.critical_coolant, cooling.profiles.len()), ("night", 55.0, 2));
    let night = &cooling.profiles[0];
    assert_eq!((night.name.as_str(), &night.fans), ("Night // really", &curve(ids::COOLANT, &[(30.5, 23), (50.0, 100)])));
    assert_eq!((&night.pump, &night.overrides), (&fixed(55), &[("2".into(), fixed(45))].into()));
    // Screens and devices are read like the rest: what cannot be read is left out.
    assert_eq!(config.screens, [("lcd:A".into(), ScreenConfig { brightness: 30, ..Default::default() })].into());
    let hub = DeviceConfig {
        parts: [("3".into(), "Front".into())].into(),
        options: [("fans".into(), OptionValue::Number(3)), ("on".into(), OptionValue::Switch(true))].into(),
        ..Default::default()
    };
    assert_eq!(config.devices, [("hub:A".into(), hub)].into());
    assert_eq!(cooling.profiles[1].name, "No id");
    assert_eq!((lighting.effect.kind, lighting.effect.speed, lighting.brightness), (EffectKind::Static, 40, 70));
    assert_eq!(lighting.effect.colors, [Rgb::new(255, 0, 0), Rgb::new(0, 255, 0)]);
    assert_eq!(
        lighting.zone_overrides.iter().map(|(key, own)| (key.as_str(), own.kind)).collect::<Vec<_>>(),
        [("a/pump", EffectKind::RainbowWave)]
    );
    let usual = ScreenConfig::default();
    assert_eq!(*screen, ScreenConfig { rotation: 180, media_id: Some("0123456789abcdef0123456789abcdef".into()), ..usual });
    assert!(config.general.fahrenheit);
}

/// From the review: one damaged value in the cooling settings could stop a fan, let it follow another sensor or pick another profile, and
/// nobody was told. Now nothing of such a text is used, so that the backup can take its place.
#[test]
fn damaged_cooling_settings_are_refused() {
    const GOOD: &str = r#"{"general":{"fahrenheit":true},
        "cooling":{"activeProfileId":"p","criticalCoolant":50,"profiles":[
        {"id":"p","name":"P","builtIn":false,"pump":{"kind":"fixed","fixedPercent":60},"fans":{"kind":"curve","sensorId":"cpu.temperature",
        "points":[{"temperature":30,"percent":0},{"temperature":40,"percent":50},{"temperature":80,"percent":100}]},
        "fanOverrides":{"1":{"fixedPercent":70},"31":{}}}]}}"#;
    let fans = curve(ids::CPU_TEMPERATURE, &[(30.0, 0), (40.0, 50), (80.0, 100)]);
    let profile = CoolingProfile {
        name: "P".into(),
        id: "p".into(),
        ..with(fans, fixed(60), &[(1, fixed(70)), (31, fixed(100))]).profiles.remove(0)
    };
    let good = CoolingConfig { active_profile_id: "p".into(), critical_coolant: 50.0, profiles: vec![profile] };
    assert_eq!(parse(GOOD).cooling, good);

    // What is there, what stands there instead, and the line that the reason names.
    let cases: [(&str, &[&str], usize); 18] = [
        (r#""activeProfileId":"p""#, &[r#""activeProfileId":7"#, r#""activeProfileId":null"#, r#""activeProfileId":"\ud800""#], 2),
        (r#""activeProfileId":"p""#, &[r#""activeProfileId":"p","\ud800":1"#], 2),
        (":50,", &[r#":"50","#, ":null,", ":true,", ":-1,", ":121,", ":1e999,", ":-1e999,"], 2),
        (r#"{"id":"p","#, &[r#"{"id":7,"#, r#"{"id":null,"#, r#"7,{"id":"p","#, r#"null,{"id":"p","#, r#"[],{"id":"p","#], 3),
        (r#""name":"P""#, &[r#""name":[]"#, r#""name":"P","\ud800":1"#], 3),
        (":false", &[r#":"no""#, ":0", ":null"], 3),
        (r#"{"kind":"fixed","fixedPercent":60}"#, &["null", "7", "[]", r#""x""#], 3),
        (r#""fixed","#, &[r#""turbo","#, r#""","#, "null,", "0,"], 3),
        (":60}", &[r#":"60"}"#, ":null}", ":-1}", ":-0.4}", ":100.4}", ":101}", ":256}", ":1e999}", ":-1e999}"], 3),
        (r#""cpu.temperature""#, &["false", "null", "7"], 3),
        (r#"[{"temperature":30,"percent":0}"#, &["[null", "[7", "[[]", r#"[{"percent":0}"#, "[{}"], 4),
        (":40,", &[r#":"40","#, ":null,", ":-1,", ":-0.1,", ":120.1,", ":1e10,", ":1e999,"], 4),
        (
            r#","percent":50"#,
            &[r#","percent":"50""#, r#","percent":null"#, r#","percent":-1"#, r#","percent":101"#, r#","percent":1e9"#],
            4,
        ),
        (r#"{"1":{"fixedPercent":70},"31":{}}"#, &["null", "7", "[]"], 5),
        (
            r#"{"fixedPercent":70}"#,
            &["null", "7", "[]", r#"{"fixedPercent":-1e999}"#, r#"{"fixedPercent":"oops"}"#, r#"{"sensorId":false}"#],
            5,
        ),
        (r#""1":"#, &[r#""":"#, r#""-1":"#, r#""+1":"#, r#""01":"#, r#""1.0":"#, r#""256":"#, r#"" 1":"#, r#""\ud800":"#], 5),
        (r#""1":"#, &[r#""a/":"#, r#""/1":"#, r#""a/b/1":"#, r#""a/ 1":"#, r#""a\n/1":"#], 5),
        (r#""31":{}"#, &[r#""31":{"fixedPercent":101}"#, r#""31":[]"#], 5),
    ];
    // The name from before, and the one since there can be several controllers.
    let new = GOOD.replace("fanOverrides", "overrides");
    assert_eq!(parse(&new).cooling, good);
    for (good, (there, damaged, line)) in [GOOD, &new].into_iter().flat_map(|good| cases.map(|case| (good, case))) {
        assert_eq!(good.matches(there).count(), 1, "{there}");
        for instead in damaged {
            let problem = RULES.parse(&good.replace(there, instead)).expect_err(instead);
            let expected =
                format!("The settings are damaged near line {line} and could not be read. Correct that line or go back to an older copy.");
            assert_eq!(problem, expected, "{instead}");
        }
    }
    for section in ["null", "7", "[]", r#""x""#, r#"{"profiles":null}"#, r#"{"profiles":{}}"#, r#"{"profiles":[{},null]}"#] {
        assert!(RULES.parse(&format!(r#"{{"cooling":{section}}}"#)).is_err(), "{section}");
    }
}

/// From the review: 900 kB of empty profiles became 58 MB of memory, and then 50 of them were kept. They are still looked at one by one.
#[test]
fn profiles_without_a_place_take_no_memory() {
    let file =
        |more: &str| format!(r#"{{"cooling":{{"activeProfileId":"LAST","profiles":[{}{more}{{"id":"last"}}]}}}}"#, "{},".repeat(300_000));
    let json = file("");
    let mut config = NoCueConfig::default();
    let used = allocation_counter::measure(|| config = parse(&json));
    assert_eq!((config.cooling.profiles.len(), config.cooling.active_profile_id.as_str()), (50, "last"));
    println!("{} bytes of settings, {} bytes of memory at most", json.len(), used.bytes_max);
    assert!(used.bytes_max < 16_000_000, "{} bytes", used.bytes_max);
    assert!(RULES.parse(&file(r#"{"pump":7},"#)).is_err());
}

/// One bad value in a design costs its element, or the background, and not the design.
#[test]
fn a_design_is_read_piece_by_piece() {
    let config = parse(
        r##"{"screen":{"face":"slides","design":{"name":"Mine","author":7,"accent":"#010203","second":"red","background":{"dim":"x"},
        "elements":[{"kind":"arc","x":5},{"kind":"wheel"},null,{"x":"5"},{"text":"CPU"}]},"framing":{"zoom":"big"},"overlay":[7,{"y":3}],
        "slides":[{"seconds":5,"screen":{"face":"design","design":{"name":"Slide"}}},{"seconds":"5"},7,{"screen":{"face":"slides"}}]}}"##,
    );
    let screen = &config.screen;
    let (design, usual) = (&screen.design, Design::default());
    assert_eq!((design.name.as_str(), design.author.as_str(), design.accent, design.second), ("Mine", "", Rgb::new(1, 2, 3), usual.second));
    assert_eq!((design.elements.len(), design.elements[0].x, design.elements[1].text.as_deref()), (2, 5, Some("CPU")));
    assert_eq!((screen.framing, screen.overlay.len(), screen.overlay[0].y), (Framing::default(), 1, 3));
    assert_eq!(
        screen.slides.iter().map(|slide| (slide.seconds, slide.screen.face)).collect::<Vec<_>>(),
        [(5, ScreenFace::Design), (30, ScreenFace::Gauge)]
    );
    assert_eq!(screen.slides[0].screen.design.name, "Slide");
    // Those that cannot be shown take no place away from the others.
    let shows = r#"{"screen":{"face":"slides"}},"#.repeat(MAX_SLIDES);
    let slides = parse(&format!(r#"{{"screen":{{"slides":[{shows}{{"seconds":9}}]}}}}"#)).screen.slides;
    assert_eq!(slides.iter().map(|slide| slide.seconds).collect::<Vec<_>>(), [9]);
}

/// Hundreds of thousands of empty ones fit into a file. Only what there is room for is ever put together.
#[test]
fn slides_and_elements_without_a_place_take_no_memory() {
    let many = "{},".repeat(150_000) + "{}";
    for json in [
        format!(r#"{{"screen":{{"slides":[{many}]}}}}"#),
        format!(r#"{{"screen":{{"overlay":[{many}],"design":{{"elements":[{many}]}}}}}}"#),
        format!(r#"{{"scenes":[{many}]}}"#),
    ] {
        let mut config = NoCueConfig::default();
        let used = allocation_counter::measure(|| config = parse(&json));
        assert_safe(&config);
        let (screen, scenes) = (&config.screen, config.scenes.len());
        assert!(scenes == 50 || screen.slides.len() == 20 || screen.overlay.len() == 12 && screen.design.elements.len() == 12);
        assert!(used.bytes_max < 16_000_000, "{} bytes", used.bytes_max);
    }
}

#[test]
fn unreadable_text_gives_a_reason() {
    let deep = "[".repeat(5000);
    let texts =
        ["", "   ", "null", "[]", "5", "\"x\"", "{", "{\"cooling\":{]}", "{\"a\":1,,\"b\":2}", "{} {}", "/* no end", "not json", &deep];
    for text in texts {
        let problem = RULES.parse(text).unwrap_err();
        assert!(problem.starts_with("The settings are damaged"), "{text}: {problem}");
    }
}

/// Running out of stack is the one failure that nothing can catch: it ends the whole service.
#[test]
fn endless_nesting_does_not_run_out_of_stack() {
    let nest = format!("{}{}", "[".repeat(150_000), "]".repeat(150_000));
    let maps = format!("{}1{}", "{\"a\":".repeat(100_000), "}".repeat(100_000));
    let with = |json: &str| RULES.parse(&json.replace("NEST", &nest).replace("MAPS", &maps));
    let config = with(
        r#"{"cooling":{"activeProfileId":"max","later":NEST,"profiles":[{"later":MAPS}]},"screen":{"mediaId":MAPS},"later":NEST,
        "lighting":{"effect":MAPS,"zoneOverrides":{"a/b":NEST,"a/c":{"colors":NEST}}}}"#,
    )
    .unwrap();
    assert_safe(&config);
    assert_eq!((config.cooling.active_profile_id.as_str(), config.cooling.profiles.len()), ("max", 1));
    for cooling in [
        "NEST",
        r#"{"profiles":NEST}"#,
        r#"{"profiles":[NEST]}"#,
        r#"{"profiles":[{"id":NEST}]}"#,
        r#"{"profiles":[{"fans":{"kind":MAPS}}]}"#,
        r#"{"profiles":[{"fans":{"points":[MAPS,NEST,{"temperature":NEST}]}}]}"#,
        r#"{"profiles":[{"fanOverrides":{"1":NEST}}]}"#,
    ] {
        assert!(with(&format!(r#"{{"cooling":{cooling}}}"#)).is_err(), "{cooling}");
    }
    // A slide has a screen, and that could have slides again, and so on without an end.
    let slides = format!("{}{}", r#"{"slides":[{"screen":"#.repeat(50_000), "7".to_owned() + &"}]}".repeat(50_000));
    let config = parse(&format!(r#"{{"screen":{slides},"screens":{{"lcd:1":{slides}}}}}"#));
    assert_eq!((config.screen.slides.len(), config.screen.slides[0].screen.slides.len()), (1, 0));
    assert!(RULES.parse(&nest).is_err() && RULES.parse(&nest[..200_000]).is_err());
}

#[test]
fn the_reason_names_the_line() {
    let problem = "The settings are damaged near line 3 and could not be read. Correct that line or go back to an older copy.";
    for json in [
        "{\n\"version\": 1,\n\"cooling\": oops\n}",
        "{ // one\n/* two\n three */ oops }",
        "{\n\"a\": 1,\n]",
        // In its proper place, but of the wrong kind.
        "{ // one\n\"cooling\":\n7 }",
        "{ \"cooling\": { /* one\n\n*/ \"profiles\": 7, } }",
        "{\"cooling\":{\"profiles\":[{},\n{},\n{\"id\":7}]}}",
        "{\"cooling\":{\"profiles\":[{\"pump\":{\n\n\"fixedPercent\":true}}]}}",
        // The first of two.
        "{\"cooling\":{\"activeProfileId\":\n\n7,\"criticalCoolant\":\n\n\n\"hot\"}}",
    ] {
        assert_eq!(RULES.parse(json).unwrap_err(), problem, "{json}");
    }
}

#[test]
fn a_missing_value_means_its_default_and_never_zero() {
    let config = parse(
        r#"{"screen":{},"lighting":{},"general":{},"cooling":{"profiles":[{"id":"a","name":"A","fans":{},"pump":{"kind":"curve"}}]}}"#,
    );
    assert_eq!(
        (&config.screen, &config.lighting, &config.general),
        (&ScreenConfig::default(), &LightingConfig::default(), &GeneralConfig::default())
    );
    let profile = &config.cooling.profiles[0];
    assert_eq!(profile.fans, fixed(100));
    assert!(profile.pump.points.iter().all(|p| p.percent == 100));
}

#[test]
fn a_newer_version_is_refused_and_an_odd_one_is_not() {
    for newer in ["2", "99999999999", "1.5", "1e999"] {
        let problem = RULES.parse(&format!(r#"{{"version":{newer},"cooling":7}}"#)).unwrap_err();
        assert_eq!(problem, "These settings were saved by a newer version of noCUE. Update noCUE to use them.", "{newer}");
    }
    for odd in ["0", "-4", "\"1\"", "null", "1", "-1e999"] {
        assert_eq!(parse(&format!(r#"{{"version":{odd}}}"#)).version, CONFIG_VERSION, "{odd}");
    }
}

#[test]
fn text_from_notepad_and_huge_text_are_handled() {
    assert_eq!(parse("\u{feff}{}"), NoCueConfig::default());
    assert_eq!(RULES.parse(&" ".repeat(5_000_000)).unwrap_err(), "The settings are too large to be noCUE settings, so they were not used.");
    // So much damage that an older copy is the better choice.
    let bad = |count| format!(r#"{{"lighting":{{"effect":{{"colors":[{}]}}}}}}"#, vec!["\"x\""; count].join(","));
    assert_eq!(parse(&bad(1000)), NoCueConfig::default());
    assert_eq!(RULES.parse(&bad(200_000)).unwrap_err(), "The settings are damaged and could not be read. Go back to an older copy.");
}
