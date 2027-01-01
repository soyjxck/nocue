// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in public views shared by the local API and nocuectl. Do not return
//! raw device paths, serial numbers, macros, private media or process names.
pub mod community;
pub mod controls;

use nocue_core::{
    config::{EffectKind, NoCueConfig},
    option::OptionValue,
    state::{ChannelState, SystemState},
};
use serde_json::{Value, json};

pub fn sensor_key(id: &str) -> String {
    if ["cpu.", "gpu.", "memory.", "cooler."].iter().any(|prefix| id.starts_with(prefix))
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.')
    {
        return id.to_owned();
    }
    // Device-qualified sensor IDs can contain a serial or port path.
    let key = id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |n, b| (n ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("sensor-{key:016x}")
}

pub fn public_state(s: &SystemState, config: Option<&NoCueConfig>) -> Value {
    // Keep all these preferences together when more than one EDGE is plugged in.
    // Never expose unrelated options (which can include personal labels).
    let active = s.devices.iter().filter(|d| d.connected).find_map(|d| {
        d.options.iter().find_map(|o| match &o.value {
            OptionValue::Choice(v) if o.id == "edge.dashboard" && v != "none" => Some((v, &d.options)),
            _ => None,
        })
    });
    let preset = active.map(|(preset, _)| preset);
    let edge = active.map(|(_, options)| {
        let mut style = serde_json::Map::new();
        for option in options {
            let (key, value) = match (option.id.as_str(), &option.value) {
                ("edge.columns", OptionValue::Choice(v)) if matches!(v.as_str(), "2" | "3" | "6") => ("columns", json!(v)),
                ("edge.brightness", OptionValue::Number(v)) => ("brightness", json!(v.clamp(&10, &100))),
                ("edge.contrast", OptionValue::Number(v)) => ("contrast", json!(v.clamp(&50, &150))),
                ("edge.charts", OptionValue::Switch(v)) => ("charts", json!(v)),
                _ => continue,
            };
            style.insert(key.into(), value);
        }
        style
    });
    let mut doc = serde_json::Map::new();
    doc.insert("cooling".into(), json!(s.cooling));
    doc.insert("profile".into(), json!(s.active_profile_id));
    doc.insert("preset".into(), json!(preset));
    doc.insert("edge".into(), json!(edge));
    for key in ["controls", "settings", "lcd", "zones", "devices", "channels", "sensors", "alerts", "scenes"] {
        if let Some(value) = resource(key, s, config) {
            doc.insert(key.into(), value);
        }
    }
    Value::Object(doc)
}

/// Project a single dashboard field. A poll for one reading must not rebuild
/// the entire device tree, profile catalogue and zone override list.
pub fn resource(key: &str, s: &SystemState, config: Option<&NoCueConfig>) -> Option<Value> {
    Some(match key {
        "controls" => config.map_or(Value::Null, control_summary),
        "settings" => config.map_or(Value::Null, controls::settings),
        "lcd" => config.map_or(Value::Null, controls::lcd),
        "zones" => config.map_or(Value::Null, |c| controls::zones(s, c)),
        "devices" => Value::Array(
            s.devices
                .iter()
                .map(|d| json!({"name":d.name,"kind":d.kind,"connected":d.connected,"firmware":d.firmware,"zones":d.zones.len()}))
                .collect(),
        ),
        "channels" => Value::Array(s.channels.iter().map(channel).collect()),
        "sensors" => Value::Array(
            s.sensors
                .iter()
                .map(|sensor| json!({"key":sensor_key(&sensor.id),"name":sensor.name,"kind":sensor.kind,"value":s.values.get(&sensor.id)}))
                .collect(),
        ),
        "alerts" => alerts(s),
        "scenes" => scenes(s, config),
        _ => return None,
    })
}

pub fn channel(c: &ChannelState) -> Value {
    json!({"name":c.name,"kind":c.kind,"rpm":c.rpm,"duty":c.duty,"target":c.target})
}

pub fn alerts(s: &SystemState) -> Value {
    Value::Array(s.alerts.iter().map(|a| json!({"level":a.level,"message":a.message})).collect())
}

pub fn scenes(s: &SystemState, config: Option<&NoCueConfig>) -> Value {
    Value::Array(
        config
            .into_iter()
            .flat_map(|c| &c.scenes)
            .map(|scene| json!({"id":scene.id,"name":scene.name,"active":s.scenes.contains(&scene.id)}))
            .collect(),
    )
}

fn control_summary(config: &NoCueConfig) -> Value {
    let profiles =
        crate::catalog::built_in().iter().chain(&config.cooling.profiles).map(|p| json!({"id":p.id,"name":p.name})).collect::<Vec<_>>();
    let effects = EffectKind::ALL.iter().map(|k| json!({"id":k,"name":k.name()})).collect::<Vec<_>>();
    json!({"profile":config.cooling.active_profile_id,"profiles":profiles,"lights":config.lighting.enabled,
        "brightness":config.lighting.brightness,"effect":config.lighting.effect.kind,"effects":effects})
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocue_core::sensor::{SensorInfo, SensorKind};

    #[test]
    fn individual_reads_match_the_dashboard_and_are_limited_to_public_resources() {
        let mut state = SystemState::default();
        state.sensors.push(SensorInfo::new("cooler:PRIVATE/coolant", "Water", SensorKind::Temperature));
        state.values.insert("cooler:PRIVATE/coolant".into(), 32.0);
        let saved = NoCueConfig::default();
        for config in [None, Some(&saved)] {
            let full = public_state(&state, config);
            assert_eq!(full.as_object().unwrap().len(), 13);
            for key in ["alerts", "sensors", "channels", "devices", "scenes", "settings", "zones", "lcd", "controls"] {
                assert_eq!(resource(key, &state, config).as_ref(), full.get(key), "{key}");
            }
            assert_eq!(full["sensors"][0]["value"], 32.0);
            assert!(!full.to_string().contains("PRIVATE"));
            assert_eq!(full["controls"].is_null(), config.is_none());
            assert!(resource("config", &state, config).is_none());
        }
    }
}
