// SPDX-License-Identifier: GPL-3.0-or-later
//! One test per seed, so that they run side by side.
use nocue_core::config::ConfigRules;
use serde_json::Value;

use super::{
    Any,
    rules::{assert_safe, example},
};
use crate::Rules;

fn nonsense_becomes_safe(seed: u64) {
    let mut any = Any(seed);
    for _ in 0..400 {
        let clean = Rules.normalize(any.config());
        assert_safe(&clean);
        assert_eq!(Rules.normalize(clean.clone()), clean);
        assert_eq!(Rules.parse(&Rules.to_json(&clean)).as_ref(), Ok(&clean));
    }
}

fn damage_is_survived(seed: u64) {
    let mut any = Any(seed);
    let good = Rules.to_json(&example());
    let mut readable = 0;
    for i in 0..1000 {
        let text = if i % 2 == 0 {
            with_lost_characters(&mut any, &good)
        } else {
            let mut root: Value = serde_json::from_str(&good).unwrap();
            let places = 1 + any.below(5);
            (0..places).for_each(|_| spoil(&mut any, &mut root));
            with_junk(&mut any, &root, &JUNK)
        };
        match Rules.parse(&text) {
            Ok(config) => {
                readable += 1;
                assert_safe(&config);
            }
            Err(problem) => assert!(problem.contains("settings"), "{problem}"),
        }
    }
    println!("{readable} of 1000 were readable");
    assert!(readable > 200, "only {readable} were readable");
}

/// These cannot be right anywhere in the cooling settings, so there must never be cooling settings with one of them.
fn damaged_cooling_is_refused(seed: u64) {
    const NEVER: [&str; 7] = ["null", "-1", "1e999", "-1e999", "[null]", "\"\\ud800\"", "99999999999999999999"];
    let mut any = Any(seed);
    let good: Value = serde_json::from_str(&Rules.to_json(&example())).unwrap();
    for _ in 0..500 {
        let mut root = good.clone();
        // In an empty list there is nothing to spoil.
        while root == good {
            spoil(&mut any, &mut root["cooling"]);
        }
        let text = with_junk(&mut any, &root, &NEVER);
        let problem = Rules.parse(&text).expect_err(&text);
        assert!(problem.starts_with("The settings are damaged near line 1 "), "{problem}");
    }
}

/// A colour that cannot be read is no reason to go back to older fan speeds. In the list of devices that goes for their names and options, but
/// not for the device itself: whether noCUE may control it is in there.
fn damage_elsewhere_costs_no_cooling(seed: u64) {
    let mut any = Any(seed);
    let good: Value = serde_json::from_str(&Rules.to_json(&example())).unwrap();
    for _ in 0..500 {
        let mut root = good.clone();
        for _ in 0..=any.below(5) {
            let section = any.one(&["lighting", "screen", "screens", "parts", "options", "general", "of a scene"]);
            let section = match section {
                "parts" | "options" => &mut root["devices"]["cooler:1"][section],
                "of a scene" => &mut root["scenes"][1][any.one(&["lighting", "screen", "screens", "options"])],
                _ => &mut root[section],
            };
            if any.chance(0.05) { *section = "JUNK".into() } else { spoil(&mut any, section) }
        }
        let text = with_junk(&mut any, &root, &JUNK);
        let config = Rules.parse(&text).unwrap_or_else(|problem| panic!("{problem}\n{text}"));
        assert_safe(&config);
        assert_eq!(config.cooling, example().cooling);
    }
}

/// Characters lost, doubled or changed, as on a failing disk.
fn with_lost_characters(any: &mut Any, text: &str) -> String {
    let mut chars: Vec<_> = text.chars().collect();
    for _ in 0..=any.below(3) {
        let at = any.below(chars.len());
        match any.below(3) {
            0 => drop(chars.remove(at)),
            1 => chars.insert(at, any.one(&chars)),
            _ => chars[at] = char::from(32 + any.below(95) as u8),
        }
    }
    chars.into_iter().collect()
}

const JUNK: [&str; 11] = ["null", "\"x\"", "-1", "1e999", "[]", "{}", "[null]", "true", "3.7", "\"\\ud800\"", "99999999999999999999"];

/// The text with something else in every place that was spoilt.
fn with_junk(any: &mut Any, root: &Value, junk: &[&str]) -> String {
    let mut text = root.to_string();
    while text.contains("\"JUNK\"") {
        text = text.replacen("\"JUNK\"", any.one(junk), 1);
    }
    text
}

/// Marks a random value for `with_junk`.
fn spoil(any: &mut Any, node: &mut Value) {
    let child = match node {
        Value::Object(map) if !map.is_empty() => {
            let n = any.below(map.len());
            map.values_mut().nth(n)
        }
        Value::Array(list) if !list.is_empty() => {
            let n = any.below(list.len());
            list.get_mut(n)
        }
        _ => None,
    };
    match child {
        Some(inner @ (Value::Object(_) | Value::Array(_))) if any.chance(0.85) => spoil(any, inner),
        Some(value) => *value = "JUNK".into(),
        None => {}
    }
}

macro_rules! seeds {
    ($($name:ident: $seed:expr),*) => {$(
        mod $name {
            #[test]
            fn any_nonsense_becomes_safe_and_stays_the_same_the_second_time() {
                super::nonsense_becomes_safe($seed);
            }

            #[test]
            fn text_with_random_damage_never_gives_unsafe_settings() {
                super::damage_is_survived($seed);
            }

            #[test]
            fn cooling_settings_with_random_damage_are_refused() {
                super::damaged_cooling_is_refused($seed);
            }

            #[test]
            fn random_damage_elsewhere_costs_no_cooling() {
                super::damage_elsewhere_costs_no_cooling($seed);
            }
        }
    )*};
}

seeds!(seed_99: 99, seed_7: 7, seed_20261230: 20_261_230, seed_31337: 31_337);
