// SPDX-License-Identifier: GPL-3.0-or-later
//! Public settings and lighting addresses shared by the dashboard, CLI and MCP.
//! Include only named public fields, even when a new service setting is added.
use super::sensor_key;
use nocue_core::{
    config::{ChannelRule, EffectKind, NoCueConfig, RuleKind, channel_key},
    device::LedZone,
    ipc::{Adjustment, Request},
    state::{DeviceState, SystemState},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::hash::{DefaultHasher, Hash, Hasher};

pub fn settings(c: &NoCueConfig) -> Value {
    let e = &c.lighting.effect;
    json!({
        "fahrenheit":c.general.fahrenheit,"criticalCoolantC":c.cooling.critical_coolant,
        "effect":e.kind,"colors":e.colors,"speed":e.speed,"reverse":e.reverse,
        "hasSpeed":e.kind.has_speed(),"hasDirection":e.kind.has_direction()
    })
}

pub fn lcd(c: &NoCueConfig) -> Value {
    let screen = &c.screen;
    json!({
        "enabled":screen.enabled,"brightness":screen.brightness,"rotation":screen.rotation,
        "face":screen.face,"clock24":screen.clock_24_hour,"overrides":c.screens.len(),
        "primary":sensor_key(&screen.primary_sensor_id),"secondary":sensor_key(&screen.secondary_sensor_id)
    })
}

fn rule(r: &ChannelRule) -> Value {
    match r.kind {
        RuleKind::Fixed => json!({"kind":r.kind,"percent":r.fixed_percent}),
        RuleKind::Curve => json!({"kind":r.kind,"sensor":sensor_key(&r.sensor_id),"points":r.points}),
        RuleKind::Rpm => json!({"kind":r.kind,"targetRpm":r.target_rpm}),
    }
}

/// Only send the full curve catalogue on demand. Override keys can contain device paths.
pub fn profiles(c: &NoCueConfig) -> Value {
    let rows = crate::catalog::built_in().iter().chain(&c.cooling.profiles).map(|p| {
        json!({"id":p.id,"name":p.name,"builtIn":p.built_in,"selected":p.id==c.cooling.active_profile_id,
            "pump":rule(&p.pump),"fans":rule(&p.fans),"groupRules":p.groups.len(),"overrides":p.overrides.len()})
    });
    Value::Array(rows.collect())
}

/// Keep the studio's original keys. Include the length so a layout cannot silently target a replacement strip.
pub fn live_zones(s: &SystemState) -> impl Iterator<Item = (String, &DeviceState, &LedZone)> {
    s.devices
        .iter()
        .filter(|d| d.connected && !d.needs_consent && d.problem.is_none() && (1..=256).contains(&d.id.len()))
        .flat_map(|d| {
            d.zones.iter().filter(|z| (1..=4096).contains(&z.count) && (1..=256).contains(&z.id.len())).map(move |z| {
                let mut key = DefaultHasher::new();
                (&d.id, &z.id, z.count).hash(&mut key);
                (format!("z{:016x}", key.finish()), d, z)
            })
        })
        .take(256)
}

fn address(d: &DeviceState, z: &LedZone) -> Option<String> {
    let name = channel_key(&d.id, &z.id);
    (name.len() <= 256 && !name.starts_with('/') && !z.id.contains('/') && crate::rules::text(&name, 256) == name).then_some(name)
}

pub fn zones(s: &SystemState, c: &NoCueConfig) -> Value {
    let overrides = &c.lighting.zone_overrides;
    let rows = live_zones(s).filter_map(|(id, d, z)| {
        let key = address(d, z)?;
        let own = overrides.get(&key).map(|e| e.kind);
        let inherited = overrides.get(&d.id).unwrap_or(&c.lighting.effect).kind;
        Some(json!({"id":id,"name":format!("{} / {}",d.name,z.name),"leds":z.count,"shape":z.shape,
            "effect":own,"inherited":inherited}))
    });
    Value::Array(rows.collect())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum ZoneAction {
    Identify { id: String },
    Set { id: String, effect: EffectKind },
    Inherit { id: String },
}

impl ZoneAction {
    /// Resolve on every submission and again after any interactive approval. Never pass a raw path from the caller.
    pub fn resolve(&self, state: &SystemState, config: &NoCueConfig) -> Option<(Request, String)> {
        let (Self::Identify { id } | Self::Set { id, .. } | Self::Inherit { id }) = self;
        let mut matches = live_zones(state).filter(|(key, _, _)| key == id);
        let (_, d, z) = matches.next()?;
        let zone = address(d, z)?;
        if matches.next().is_some() || state.devices.iter().any(|other| other.id == zone) {
            return None;
        }
        let label = format!("{} / {} ({id})", d.name, z.name);
        let (effect, message) = match self {
            Self::Identify { .. } => return Some((Request::Identify { zone }, format!("Flash {label} white briefly"))),
            Self::Set { effect, .. } => (Some(*effect), format!("Set {label} to the {} effect", effect.name())),
            Self::Inherit { .. } => (None, format!("Remove the effect override on {label}")),
        };
        let change = Adjustment::ZoneEffect { zone, effect };
        change.valid(config).then_some((Request::Adjust(change), message))
    }
}
