// SPDX-License-Identifier: GPL-3.0-or-later
//! What is being changed on the lights page: everything, a device, or one part of it. Whose effect that has now, and the way back to doing
//! what the others do.

use nocue_core::{
    config::{EffectSettings, LightingConfig},
    state::SystemState,
};

use super::{
    names::{self, Names},
    origin::{Origin, belongs_to, has_own_light, zone_key},
};

/// Stands for everything. No device has such an id.
pub const EVERYTHING: &str = "*everything";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Everything,
    Device(String),
    /// One part of a device: the ids of both.
    Part(String, String),
}

impl Target {
    pub fn from_key(key: &str) -> Self {
        match key.split_once('/') {
            _ if key == EVERYTHING => Self::Everything,
            Some((device, zone)) => Self::Part(device.into(), zone.into()),
            None => Self::Device(key.into()),
        }
    }

    pub fn key(&self) -> String {
        match self {
            Self::Everything => EVERYTHING.into(),
            Self::Device(device) => device.clone(),
            Self::Part(device, zone) => zone_key(device, zone),
        }
    }

    pub fn device(&self) -> Option<&str> {
        match self {
            Self::Everything => None,
            Self::Device(device) | Self::Part(device, _) => Some(device),
        }
    }

    pub fn is_there(&self, hardware: &SystemState) -> bool {
        match self {
            Self::Everything => true,
            Self::Device(device) => !zones(hardware, device).is_empty(),
            Self::Part(device, zone) => zones(hardware, device).contains(&zone.as_str()),
        }
    }

    /// Something to flash: the part, or the only one of the device.
    pub fn light(&self, hardware: &SystemState) -> Option<String> {
        match self {
            Self::Everything => None,
            Self::Device(device) => only_zone(hardware, device).map(|zone| zone_key(device, zone)),
            Self::Part(..) => Some(self.key()),
        }
    }

    /// Where an effect of its own is stored.
    fn own_key(&self, config: &LightingConfig, hardware: &SystemState) -> Option<String> {
        match self {
            Self::Everything => None,
            // The only part of a device is the device. It may have been set as either of them.
            Self::Device(device) => {
                let zone = self.light(hardware).filter(|key| config.zone_overrides.contains_key(key));
                Some(zone.unwrap_or_else(|| device.clone()))
            }
            Self::Part(..) => Some(self.key()),
        }
    }

    /// What it does, and whose effect that is.
    pub fn effect<'a>(&self, config: &'a LightingConfig, hardware: &SystemState) -> (Origin, &'a EffectSettings) {
        let own = self.own_key(config, hardware).and_then(|key| config.zone_overrides.get(&key));
        let whole = || if let Self::Part(device, _) = self { config.zone_overrides.get(device) } else { None };
        own.map(|effect| (Origin::Own, effect))
            .or_else(|| whole().map(|effect| (Origin::Device, effect)))
            .unwrap_or((Origin::Common, &config.effect))
    }

    /// Its own effect, for changing it. Without one yet, it gets a copy of the one it follows, so that nothing else changes.
    pub fn effect_mut<'a>(&self, config: &'a mut LightingConfig, hardware: &SystemState) -> &'a mut EffectSettings {
        let now = self.effect(config, hardware).1.clone();
        match self.own_key(config, hardware) {
            None => &mut config.effect,
            Some(key) => config.zone_overrides.entry(key).or_insert(now),
        }
    }

    /// Whether it or anything on it goes its own way, so that there is a way back.
    pub fn can_follow(&self, config: &LightingConfig) -> bool {
        match self {
            Self::Everything => !config.zone_overrides.is_empty(),
            Self::Device(device) => has_own_light(config, device),
            Self::Part(..) => config.zone_overrides.contains_key(&self.key()),
        }
    }

    /// Back to what the others do. A device takes everything on it along.
    pub fn follow(&self, config: &mut LightingConfig) {
        match self {
            Self::Everything => config.zone_overrides.clear(),
            Self::Device(device) => config.zone_overrides.retain(|key, _| !belongs_to(key, device)),
            Self::Part(..) => {
                config.zone_overrides.remove(&self.key());
            }
        }
    }

    pub fn follow_label(&self, config: &LightingConfig, names: Names<'_>) -> String {
        match self {
            Self::Everything => "Make everything the same".into(),
            Self::Part(device, _) if config.zone_overrides.contains_key(device) => format!("Same as {}", names.device(device)),
            _ => "Same as everything".into(),
        }
    }

    pub fn name(&self, hardware: &SystemState, names: Names<'_>) -> String {
        match self {
            Self::Everything => "Everything".into(),
            Self::Device(device) => names.device(device),
            Self::Part(device, zone) => {
                let zone = hardware.devices.iter().filter(|d| d.id == *device).flat_map(|d| &d.zones).find(|z| z.id == *zone);
                zone.map(|zone| names.zone(device, zone)).unwrap_or_default()
            }
        }
    }

    /// Says whose effect it has, and who goes their own way. Empty when everything does the same.
    pub fn note(&self, config: &LightingConfig, hardware: &SystemState, names: Names<'_>) -> String {
        let name = self.name(hardware, names);
        let (origin, _) = self.effect(config, hardware);
        let others = names::list(&self.others(config, hardware, names));
        match self {
            Self::Everything if others.is_empty() => String::new(),
            Self::Everything => format!("With effects of their own: {others}."),
            Self::Device(_) if origin == Origin::Own && others.is_empty() => format!("{name} has an effect of its own."),
            Self::Device(_) if origin == Origin::Own => format!("{name} has an effect of its own, and so do some parts of it: {others}."),
            Self::Device(_) if !others.is_empty() => format!("{name} does the same as everything else, except for: {others}."),
            Self::Device(_) => format!("{name} does the same as everything else. Pick an effect to change only this device."),
            Self::Part(device, _) => match origin {
                Origin::Own => format!("{name} has an effect of its own."),
                Origin::Device => {
                    format!("{name} does the same as the rest of {}. Pick an effect to change only this part.", names.device(device))
                }
                // Only fans have groups.
                Origin::Group | Origin::Common => {
                    format!("{name} does the same as everything else. Pick an effect to change only this part.")
                }
            },
        }
    }

    /// Those within it that go their own way, by name. Also the ones that aren't here now: nothing stays hidden.
    fn others(&self, config: &LightingConfig, hardware: &SystemState, names: Names<'_>) -> Vec<String> {
        let own_key = self.own_key(config, hardware);
        let is_within = |key: &str| match self {
            Self::Everything => true,
            Self::Device(device) => belongs_to(key, device) && Some(key) != own_key.as_deref(),
            Self::Part(..) => false,
        };
        let name = |key: &str| {
            let other = Self::from_key(key);
            let name = other.name(hardware, names);
            let device = other.device().map(|device| names.device(device)).unwrap_or_default();
            match (self, &other) {
                (_, Self::Part(..)) if name.is_empty() => device,
                // "Fan 1" says little when there are several devices.
                (Self::Everything, Self::Part(..)) if lit(hardware) > 1 => format!("{name} of {device}"),
                _ => name,
            }
        };
        let mut found: Vec<String> = config.zone_overrides.keys().filter(|key| is_within(key)).map(|key| name(key)).collect();
        found.dedup();
        found
    }
}

fn zones<'a>(hardware: &'a SystemState, device: &str) -> Vec<&'a str> {
    hardware.devices.iter().filter(|d| d.id == device).flat_map(|d| &d.zones).map(|z| z.id.as_str()).collect()
}

fn only_zone<'a>(hardware: &'a SystemState, device: &str) -> Option<&'a str> {
    match zones(hardware, device).as_slice() {
        [only] => Some(only),
        _ => None,
    }
}

/// How many devices have lights.
fn lit(hardware: &SystemState) -> usize {
    hardware.devices.iter().filter(|d| !d.zones.is_empty()).count()
}

#[cfg(test)]
mod tests {
    use nocue_core::{device::LedShape, state::DeviceState};

    use super::*;
    use crate::demo::service::{device, zone};

    fn hardware() -> SystemState {
        let lit = |id: &str, name: &str, zones: &[&str]| DeviceState {
            id: id.into(),
            name: name.into(),
            zones: zones.iter().map(|name| zone(&name.to_lowercase(), name, LedShape::Dot, 0, 1)).collect(),
            ..device()
        };
        SystemState {
            devices: vec![lit("hub", "Hub", &["Pump", "Fan"]), lit("keys", "Keyboard", &["All"]), lit("psu", "Power", &[])],
            ..Default::default()
        }
    }

    fn effect(speed: u8) -> EffectSettings {
        EffectSettings { speed, ..Default::default() }
    }

    fn config(own: &[(&str, u8)]) -> LightingConfig {
        let zone_overrides = own.iter().map(|(key, speed)| ((*key).to_string(), effect(*speed))).collect();
        LightingConfig { effect: effect(9), zone_overrides, ..Default::default() }
    }

    fn part(device: &str, zone: &str) -> Target {
        Target::Part(device.into(), zone.into())
    }

    #[test]
    fn a_key_leads_back_to_what_it_stands_for() {
        for target in [Target::Everything, Target::Device("hub".into()), part("hub", "fan")] {
            assert_eq!(Target::from_key(&target.key()), target);
        }
        let is_there =
            [Target::Everything, Target::Device("hub".into()), Target::Device("psu".into()), part("hub", "fan"), part("hub", "x")];
        assert_eq!(is_there.map(|target| target.is_there(&hardware())), [true, true, false, true, false]);
        assert_eq!(Target::Device("keys".into()).light(&hardware()).as_deref(), Some("keys/all"), "its only light");
        assert_eq!(Target::Device("hub".into()).light(&hardware()), None);
    }

    #[test]
    fn a_change_only_reaches_what_was_chosen() {
        let (hardware, mut config) = (hardware(), config(&[]));
        part("hub", "fan").effect_mut(&mut config, &hardware).speed = 1;
        assert_eq!(config, self::config(&[("hub/fan", 1)]));
        Target::Device("hub".into()).effect_mut(&mut config, &hardware).speed = 2;
        assert_eq!(config, self::config(&[("hub", 2), ("hub/fan", 1)]), "what has its own keeps it");
        assert_eq!(part("hub", "pump").effect(&config, &hardware).0, Origin::Device);
        part("hub", "pump").effect_mut(&mut config, &hardware).reverse = true;
        assert_eq!(config.zone_overrides["hub/pump"], EffectSettings { reverse: true, ..effect(2) }, "a copy of what it did");
        Target::Everything.effect_mut(&mut config, &hardware).speed = 5;
        assert_eq!((config.effect.speed, config.zone_overrides.len()), (5, 3));
    }

    #[test]
    fn the_only_part_of_a_device_is_the_device() {
        let (hardware, keyboard) = (hardware(), Target::Device("keys".into()));
        let mut config = config(&[("keys/all", 1)]);
        assert_eq!(keyboard.effect(&config, &hardware), (Origin::Own, &effect(1)));
        keyboard.effect_mut(&mut config, &hardware).speed = 2;
        assert_eq!(config, self::config(&[("keys/all", 2)]), "nothing hides behind it");
        assert_eq!(keyboard.note(&config, &hardware, names(&hardware)), "Keyboard has an effect of its own.");
        keyboard.follow(&mut config);
        keyboard.effect_mut(&mut config, &hardware).speed = 3;
        assert_eq!(config, self::config(&[("keys", 3)]));
    }

    fn names(hardware: &SystemState) -> Names<'_> {
        Names { own: None, hardware: Some(hardware) }
    }

    #[test]
    fn there_is_always_a_way_back() {
        let hardware = hardware();
        let all = [("hub", 1), ("hub/fan", 2), ("keys", 3), ("gone/x", 4)];
        for (target, label, left) in [
            (part("hub", "fan"), "Same as Hub", &[("hub", 1), ("keys", 3), ("gone/x", 4)][..]),
            (Target::Device("hub".into()), "Same as everything", &[("keys", 3), ("gone/x", 4)]),
            (Target::Everything, "Make everything the same", &[]),
        ] {
            let mut config = config(&all);
            assert!(target.can_follow(&config));
            assert_eq!(target.follow_label(&config, names(&hardware)), label);
            target.follow(&mut config);
            assert_eq!(config, self::config(left));
            assert!(!target.can_follow(&config));
        }
        assert!(!part("hub", "pump").can_follow(&config(&all)), "it follows already");
        assert_eq!(part("hub", "fan").follow_label(&config(&[("hub/fan", 1)]), names(&hardware)), "Same as everything");
    }

    #[test]
    fn the_note_says_whose_effect_it_is() {
        let hardware = hardware();
        let note = |target: Target, own: &[(&str, u8)]| target.note(&config(own), &hardware, names(&hardware));
        let hub = || Target::Device("hub".into());
        assert_eq!(note(Target::Everything, &[]), "");
        assert_eq!(note(Target::Everything, &[("keys", 1), ("hub/fan", 1)]), "With effects of their own: Fan of Hub and Keyboard.");
        assert_eq!(note(Target::Everything, &[("gone:1/x", 1), ("gone:1/y", 1)]), "With effects of their own: Gone.", "it isn't here now");
        assert_eq!(note(hub(), &[]), "Hub does the same as everything else. Pick an effect to change only this device.");
        assert_eq!(note(hub(), &[("hub/fan", 1)]), "Hub does the same as everything else, except for: Fan.");
        assert_eq!(note(hub(), &[("hub", 1)]), "Hub has an effect of its own.");
        assert_eq!(
            note(hub(), &[("hub", 1), ("hub/fan", 1), ("hub/pump", 1)]),
            "Hub has an effect of its own, and so do some parts of it: Fan and Pump."
        );
        assert_eq!(note(part("hub", "fan"), &[]), "Fan does the same as everything else. Pick an effect to change only this part.");
        assert_eq!(
            note(part("hub", "fan"), &[("hub", 1)]),
            "Fan does the same as the rest of Hub. Pick an effect to change only this part."
        );
        assert_eq!(note(part("hub", "fan"), &[("hub/fan", 1)]), "Fan has an effect of its own.");
    }
}
