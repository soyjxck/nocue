// SPDX-License-Identifier: GPL-3.0-or-later
//! Derive all dependent ranges from the last verified tables.
use super::*;
use nocue_bragi::{Actuation, ActuationEdit, RapidEdit, RapidTrigger};
use std::collections::BTreeMap;

fn distance(min: u8, max: u8) -> OptionKind {
    OptionKind::Number { min: min.into(), max: max.into(), step: 1, unit: "× 0.1 mm".into() }
}

impl Settings {
    pub fn has_actuation(&self) -> bool {
        self.items.iter().any(|i| i.option.id.starts_with("actuation."))
    }

    fn replace(&mut self, prefix: &str, options: Vec<DeviceOption>) {
        let usual: BTreeMap<_, _> =
            self.items.iter().filter(|i| i.option.id.starts_with(prefix)).map(|i| (i.option.id.clone(), i.option.usual.clone())).collect();
        self.items.retain(|item| !item.option.id.starts_with(prefix));
        for mut option in options {
            if let Some(original) = usual.get(&option.id).filter(|v| option.kind.fits(v)) {
                option.usual = original.clone();
            }
            self.items.push(Item { option, register: None });
        }
    }

    pub fn actuation(&mut self, points: Vec<Actuation>, lights: &[u8]) {
        let mut options = Vec::new();
        for p in points.into_iter().filter(|p| lights.contains(&p.key)) {
            let Some(name) = key_label(p.key) else { continue };
            let mut add = |field: &str, group: &str, kind, value: OptionValue| {
                if !matches!(kind, OptionKind::Number { min, max, .. } if min >= max) {
                    options.push(DeviceOption {
                        id: format!("actuation.{field}{}", p.key),
                        name: name.clone(),
                        group: group.into(),
                        kind,
                        usual: value.clone(),
                        value,
                        is_kept: true,
                        reopens: false,
                    });
                }
            };
            add("", "Key actuation", distance(p.min, p.max), OptionValue::Number(p.point.into()));
            if let Some(reset) = p.reset {
                add("reset.", "Key reset", distance(1, p.point - 1), OptionValue::Number(reset.into()));
            }
            if p.secondary >= p.secondary_min() {
                add("dual.", "Enable second actuation", OptionKind::Switch, OptionValue::Switch(p.secondary_enabled));
            }
            if p.secondary_enabled {
                add("secondary.", "Second actuation", distance(p.secondary_min(), 40), OptionValue::Number(p.secondary.into()));
                if let Some(reset) = p.secondary_reset {
                    add("secondary.reset.", "Second reset", distance(1, p.secondary - 1), OptionValue::Number(reset.into()));
                }
            }
        }
        self.replace("actuation.", options);
    }

    pub fn rapid(&mut self, rapid: Option<RapidTrigger>) {
        let mut options = Vec::new();
        if let Some(rapid) = rapid {
            let mut add = |id: &str, name: &str, kind, value: OptionValue| {
                options.push(DeviceOption {
                    id: format!("rapid.{id}"),
                    name: name.into(),
                    group: "Game Mode".into(),
                    kind,
                    usual: value.clone(),
                    value,
                    is_kept: true,
                    reopens: false,
                })
            };
            if rapid.can_toggle {
                add("enabled", "Rapid Trigger", OptionKind::Switch, OptionValue::Switch(rapid.enabled));
            }
            if rapid.enabled {
                add("press", "Rapid Trigger press distance", distance(1, 10), OptionValue::Number(rapid.press.into()));
                add("release", "Rapid Trigger release distance", distance(1, 10), OptionValue::Number(rapid.release.into()));
            }
        }
        self.replace("rapid.", options);
    }
}

impl Item {
    pub fn key_edit(&self, value: &OptionValue) -> Option<(u8, ActuationEdit)> {
        let (field, key) = self.option.id.rsplit_once('.')?;
        let edit = match (field, value) {
            ("actuation", OptionValue::Number(n)) => ActuationEdit::Primary((*n).try_into().ok()?),
            ("actuation.reset", OptionValue::Number(n)) => ActuationEdit::Reset((*n).try_into().ok()?),
            ("actuation.dual", OptionValue::Switch(on)) => ActuationEdit::EnableSecondary(*on),
            ("actuation.secondary", OptionValue::Number(n)) => ActuationEdit::Secondary((*n).try_into().ok()?),
            ("actuation.secondary.reset", OptionValue::Number(n)) => ActuationEdit::SecondaryReset((*n).try_into().ok()?),
            _ => return None,
        };
        Some((key.parse().ok()?, edit))
    }

    pub fn rapid_edit(&self, value: &OptionValue) -> Option<RapidEdit> {
        match (self.option.id.as_str(), value) {
            ("rapid.enabled", OptionValue::Switch(on)) => Some(RapidEdit::Enable(*on)),
            ("rapid.press", OptionValue::Number(n)) => Some(RapidEdit::Press((*n).try_into().ok()?)),
            ("rapid.release", OptionValue::Number(n)) => Some(RapidEdit::Release((*n).try_into().ok()?)),
            _ => None,
        }
    }
}
