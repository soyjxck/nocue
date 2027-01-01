// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in public views shared by the local API and nocuectl. Do not return
//! raw device paths, serial numbers, macros, private media or process names.
pub mod community;
pub mod controls;

use nocue_core::{
    config::{EffectKind, NoCueConfig},
    cooling::ProfileCatalog,
    option::OptionValue,
    state::SystemState,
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
    let devices = s
        .devices
        .iter()
        .map(|d| {
            json!({"name":d.name,"kind":d.kind,"connected":d.connected,
        "firmware":d.firmware,"zones":d.zones.len()})
        })
        .collect::<Vec<_>>();
    let channels = s
        .channels
        .iter()
        .map(|c| {
            json!({"name":c.name,"kind":c.kind,"rpm":c.rpm,
        "duty":c.duty,"target":c.target})
        })
        .collect::<Vec<_>>();
    let sensors = s
        .sensors
        .iter()
        .map(|sensor| {
            json!({
                "key":sensor_key(&sensor.id),"name":sensor.name,"kind":sensor.kind,"value":s.values.get(&sensor.id)
            })
        })
        .collect::<Vec<_>>();
    let alerts = s.alerts.iter().map(|a| json!({"level":a.level,"message":a.message})).collect::<Vec<_>>();
    let scenes = config
        .into_iter()
        .flat_map(|c| &c.scenes)
        .map(|scene| {
            json!({
                "id":scene.id,"name":scene.name,"active":s.scenes.contains(&scene.id)
            })
        })
        .collect::<Vec<_>>();
    let controls = config.map(|config| {
        let catalog = crate::Catalog::new();
        let profiles =
            catalog.built_in().iter().chain(&config.cooling.profiles).map(|p| json!({"id":p.id,"name":p.name})).collect::<Vec<_>>();
        let effects = EffectKind::ALL.iter().map(|k| json!({"id":k,"name":k.name()})).collect::<Vec<_>>();
        json!({"profile":config.cooling.active_profile_id,"profiles":profiles,"lights":config.lighting.enabled,
            "brightness":config.lighting.brightness,"effect":config.lighting.effect.kind,"effects":effects})
    });
    json!({"controls":controls,"settings":config.map(controls::settings),"lcd":config.map(controls::lcd),
        "zones":config.map(|c| controls::zones(s,c)),"cooling":s.cooling,"profile":s.active_profile_id,"preset":preset,"edge":edge,"devices":devices,
        "channels":channels,"sensors":sensors,"alerts":alerts,"scenes":scenes})
}
