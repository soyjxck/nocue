// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    color::Rgb,
    config::*,
    device::{ChannelKind, CoolingChannel, Fault},
    ipc::Request,
    limit::{Limit, Stop},
    option::{Choice, OptionKind, OptionValue},
};

#[test]
fn config_round_trips_with_readable_names() {
    let mut config = NoCueConfig::default();
    let fan3 =
        ChannelRule { kind: RuleKind::Curve, points: vec![CurvePoint::new(30.0, 20), CurvePoint::new(50.0, 100)], ..Default::default() };
    config.cooling.profiles.push(CoolingProfile {
        id: "x".into(),
        name: "Mine".into(),
        overrides: [(channel_key("hub:ONE", "3"), fan3)].into(),
        ..Default::default()
    });
    config.lighting.effect = EffectSettings { kind: EffectKind::RainbowWave, colors: vec![Rgb::new(1, 171, 255)], ..Default::default() };
    let json = serde_json::to_string(&config).unwrap();
    for part in [r#""kind":"rainbowWave""#, r##""#01ABFF""##, r#""overrides":{"hub:ONE/3":"#, r#""criticalCoolant":52.0"#] {
        assert!(json.contains(part), "{part} in {json}");
    }
    assert_eq!(serde_json::from_str::<NoCueConfig>(&json).unwrap(), config);
}

#[test]
fn missing_values_keep_their_safe_defaults() {
    let json = r#"{"cooling":{"profiles":[{"id":"x","fans":{"kind":"curve","points":[{"temperature":40}]}}]},"screen":{},"unknown":1}"#;
    let config: NoCueConfig = serde_json::from_str(json).unwrap();
    let profile = &config.cooling.profiles[0];
    assert_eq!((profile.pump.fixed_percent, profile.fans.points[0].percent), (100, 100));
    assert_eq!((config.cooling.critical_coolant, config.screen.brightness, config.version), (52.0, 80, CONFIG_VERSION));
}

#[test]
fn a_rule_for_one_channel_wins_and_old_settings_still_count() {
    // As noCUE has written it when it knew only one controller.
    let json = r#"{"pump":{"fixedPercent":70},"fans":{"fixedPercent":40},"fanOverrides":{"3":{"fixedPercent":55},"0":{"fixedPercent":1}}}"#;
    let mut profile: CoolingProfile = serde_json::from_str(json).unwrap();
    let channel = |index, kind| CoolingChannel { index, key: index.to_string(), kind, name: String::new(), tells_duty: true };
    let percent = |profile: &CoolingProfile, device, index, kind| profile.rule(device, &channel(index, kind)).fixed_percent;
    assert_eq!(percent(&profile, "hub:ONE", 3, ChannelKind::Fan), 55);
    assert_eq!(percent(&profile, "hub:ONE", 4, ChannelKind::Fan), 40);
    assert_eq!(percent(&profile, "hub:ONE", 0, ChannelKind::Pump), 70, "that was never a rule for a pump");
    let mut set = |key: String, fixed_percent| profile.overrides.insert(key, ChannelRule { fixed_percent, ..Default::default() });
    set(channel_key("hub:ONE", "3"), 60);
    set(channel_key("hub:ONE", "0"), 80);
    assert_eq!(percent(&profile, "hub:ONE", 3, ChannelKind::Fan), 60);
    assert_eq!(percent(&profile, "hub:TWO", 3, ChannelKind::Fan), 55);
    assert_eq!(percent(&profile, "hub:ONE", 0, ChannelKind::Pump), 80);
    // For all fans of one controller. A single one still wins, and a pump follows nothing that is meant for fans.
    profile.overrides.insert("hub:TWO".into(), ChannelRule { fixed_percent: 30, ..Default::default() });
    assert_eq!([3, 4].map(|index| percent(&profile, "hub:TWO", index, ChannelKind::Fan)), [55, 30]);
    assert_eq!(percent(&profile, "hub:TWO", 0, ChannelKind::Pump), 70);
}

/// All fans at the front with one rule, whatever controllers they hang on.
#[test]
fn a_group_of_fans_has_one_rule_and_a_pump_is_in_none() {
    let rule = |fixed_percent| ChannelRule { fixed_percent, ..Default::default() };
    let fan = |device: &str, key: &str| channel_key(device, key);
    let profile = CoolingProfile {
        fans: rule(20),
        overrides: [(fan("hub:ONE", "2"), rule(90)), ("3".into(), rule(33)), ("hub:TWO".into(), rule(22))].into(),
        groups: [("front".into(), rule(50)), ("gone".into(), rule(99))].into(),
        ..Default::default()
    };
    let front = FanGroup {
        id: "front".into(),
        name: "Front".into(),
        fans: vec![fan("hub:TWO", "1"), fan("hub:ONE", "2"), fan("hub:ONE", "3"), fan("hub:ONE", "0")],
        ..Default::default()
    };
    let back = FanGroup { id: "back".into(), radiator_of: Some("hub:ONE".into()), fans: vec![fan("hub:ONE", "4")], ..Default::default() };
    let config = NoCueConfig {
        cooling: CoolingConfig { profiles: vec![profile, CoolingProfile::default()], ..Default::default() },
        groups: vec![front, back],
        ..Default::default()
    };
    assert_eq!(config.group_of("hub:ONE/3").map(|group| group.id.as_str()), Some("front"));
    assert!(config.group_of("hub:ONE/9").is_none());
    let json = serde_json::to_string(&config).unwrap();
    assert!(json.contains(r#""radiatorOf":"hub:ONE""#), "{json}");
    let config = config.with_group_rules();
    assert_eq!(serde_json::to_string(&config).unwrap(), json, "that is only for whoever asks for a rule");
    let percent = |device: &str, index: u8, kind| {
        let channel = CoolingChannel { index, key: index.to_string(), kind, name: String::new(), tells_duty: true };
        config.cooling.profiles[0].rule(device, &channel).fixed_percent
    };
    assert_eq!(percent("hub:ONE", 2, ChannelKind::Fan), 90, "its own rule");
    assert_eq!(percent("hub:ONE", 3, ChannelKind::Fan), 50, "closer than a number that means any controller");
    assert_eq!(percent("hub:TWO", 1, ChannelKind::Fan), 50, "closer than all fans of that controller");
    assert_eq!(percent("hub:TWO", 5, ChannelKind::Fan), 22);
    assert_eq!(percent("hub:ONE", 4, ChannelKind::Fan), 20, "its group has no rule");
    assert_eq!(percent("hub:ONE", 0, ChannelKind::Pump), 100, "somebody has put the pump in a group of fans");
}

#[test]
fn a_screen_has_the_common_settings_or_its_own() {
    let mut config = NoCueConfig::default();
    config.screens.insert("lcd:ONE".into(), ScreenConfig { brightness: 5, ..Default::default() });
    assert_eq!((config.screen_of("lcd:ONE").brightness, config.screen_of("lcd:TWO").brightness), (5, 80));
}

#[test]
fn an_option_takes_only_what_fits() {
    let number = OptionKind::Number { min: 100, max: 1000, step: 50, unit: "DPI".into() };
    for (value, fits) in [(100, true), (1000, true), (150, true), (120, false), (50, false), (1050, false), (i32::MIN, false)] {
        assert_eq!(number.fits(&OptionValue::Number(value)), fits, "{value}");
    }
    // Nonsense in a driver is no reason to divide by zero.
    assert!(OptionKind::Number { min: i32::MIN, max: i32::MAX, step: 0, unit: String::new() }.fits(&OptionValue::Number(i32::MIN)));
    let choice = OptionKind::Choice(vec![Choice { id: "ql".into(), name: "QL fans".into() }]);
    assert!(choice.fits(&OptionValue::Choice("ql".into())) && !choice.fits(&OptionValue::Choice("QL fans".into())));
    assert!(OptionKind::Switch.fits(&OptionValue::Switch(false)) && !OptionKind::Switch.fits(&OptionValue::Number(1)));
    assert!(OptionKind::Color.fits(&OptionValue::Color(Rgb::WHITE)) && !number.fits(&OptionValue::Color(Rgb::WHITE)));
}

#[test]
fn colours_reject_other_text() {
    for text in ["", "red", "#12345", "#1234567", "#GG0000", "#+12345", "123456", "#é1234"] {
        assert!(text.parse::<Rgb>().is_err(), "{text}");
    }
    assert_eq!(Rgb::new(200, 100, 1).scale(f64::NAN), Rgb::BLACK);
}

#[test]
fn a_stop_wakes_a_sleeper_and_ends_calls_but_not_a_hand_back() {
    let stop = Stop::new();
    let limit = Limit::new(Duration::from_secs(60), &stop);
    let hand_back = Limit::time_only(Duration::from_secs(60));
    assert!(limit.check().is_ok() && !stop.wait(Duration::from_millis(5)));
    let start = Instant::now();
    let other = stop.clone();
    let sleeper = thread::spawn(move || other.wait(Duration::from_secs(60)));
    thread::sleep(Duration::from_millis(20));
    stop.request();
    assert!(sleeper.join().unwrap() && start.elapsed() < Duration::from_secs(5));
    assert_eq!(limit.at_most(Duration::from_secs(1)).check().unwrap_err().fault, Fault::Stopped);
    assert!(hand_back.check().is_ok());
    let short = hand_back.at_most(Duration::from_millis(5));
    thread::sleep(Duration::from_millis(10));
    assert_eq!(short.check().unwrap_err().fault, Fault::Timeout);
}

#[test]
fn requests_have_a_plain_shape() {
    assert_eq!(serde_json::to_string(&Request::Info).unwrap(), r#""info""#);
    assert_eq!(serde_json::to_string(&Request::AddMedia { name: "cat.gif".into() }).unwrap(), r#"{"addMedia":{"name":"cat.gif"}}"#);
}
