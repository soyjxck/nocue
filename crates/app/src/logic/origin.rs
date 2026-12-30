// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a setting comes from. A fan, a light or a screen can go its own way, follow what was set for its whole device, or do what all
//! others do. The app always says which of these it is, and never leaves anything behind that nobody can see.

use nocue_core::{
    config::{ChannelRule, CoolingProfile, FanGroup, LightingConfig, channel_key},
    device::ChannelKind,
    state::{ChannelState, SystemState},
};

/// The closest one first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Own,
    /// The group of fans that it is in.
    Group,
    Device,
    Common,
}

/// The rule for one channel, in a profile that has been spelled out. The same order as in `CoolingProfile::rule`.
pub fn rule<'a>(profile: &'a CoolingProfile, device: &str, key: &str, kind: ChannelKind) -> (Origin, &'a ChannelRule) {
    let id = channel_key(device, key);
    if let Some(own) = profile.overrides.get(&id) {
        return (Origin::Own, own);
    }
    if let Some(rule) = profile.of_groups.get(&id).filter(|_| kind == ChannelKind::Fan) {
        return (Origin::Group, rule);
    }
    match kind {
        ChannelKind::Pump => (Origin::Common, &profile.pump),
        ChannelKind::Fan => profile.overrides.get(device).map_or((Origin::Common, &profile.fans), |rule| (Origin::Device, rule)),
    }
}

pub fn has_own_rule(profile: &CoolingProfile, channel: &ChannelState) -> bool {
    profile.overrides.contains_key(&channel_key(&channel.device_id, &channel.key))
}

/// A number alone means that fan of every controller. That was fine while there could only be one. Now each fan gets the rule for itself,
/// so that changing one never changes another. Does nothing as long as nobody knows what is plugged in.
pub fn spell_out(profile: &mut CoolingProfile, state: Option<&SystemState>) {
    let Some(state) = state.filter(|s| !s.channels.is_empty()) else { return };
    let numbers: Vec<(String, u8)> = profile.overrides.keys().filter_map(|key| Some((key.clone(), key.parse().ok()?))).collect();
    for (key, index) in numbers {
        // A numeric rule ranks below a group in CoolingProfile::rule. Qualifying it for a grouped fan would
        // promote it above that group and silently change the speed when the user edits something else.
        let mut fans = state
            .channels
            .iter()
            .filter(|c| c.kind == ChannelKind::Fan && c.index == index)
            .filter(|c| !profile.of_groups.contains_key(&channel_key(&c.device_id, &c.key)))
            .peekable();
        // It waits for its fan.
        if fans.peek().is_none() {
            continue;
        }
        let Some(rule) = profile.overrides.remove(&key) else { continue };
        for fan in fans {
            profile.overrides.entry(channel_key(&fan.device_id, &fan.key)).or_insert_with(|| rule.clone());
        }
    }
}

/// Puts the rule of each group where its fans find it. What the service stores has it only by the group.
pub fn spread(profile: &mut CoolingProfile, groups: &[FanGroup]) {
    let ruled = groups.iter().filter_map(|group| Some((group, profile.groups.get(&group.id)?)));
    let of_groups = ruled.flat_map(|(group, rule)| group.fans.iter().map(|fan| (fan.clone(), rule.clone()))).collect();
    profile.of_groups = of_groups;
}

/// The rules in a profile that nothing here follows, because the fan or its controller isn't there now.
pub fn absent_rules(profile: &CoolingProfile, state: &SystemState) -> Vec<String> {
    let is_there = |key: &str| {
        state.channels.iter().any(|c| match key.split_once('/') {
            Some((device, channel)) => c.device_id == device && c.key == channel,
            None => c.device_id == key || c.kind == ChannelKind::Fan && c.index.to_string() == key,
        })
    };
    profile.overrides.keys().filter(|key| !is_there(key)).cloned().collect()
}

pub fn zone_key(device: &str, zone: &str) -> String {
    format!("{device}/{zone}")
}

/// Whether a device or anything on it goes its own way.
pub fn has_own_light(config: &LightingConfig, device: &str) -> bool {
    config.zone_overrides.keys().any(|key| belongs_to(key, device))
}

/// Whether a key is that of the device or of one of its parts.
pub fn belongs_to(key: &str, device: &str) -> bool {
    key.strip_prefix(device).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use nocue_core::{config::EffectSettings, device::CoolingChannel};

    use super::*;
    use crate::demo::service;

    fn fixed(percent: u8) -> ChannelRule {
        ChannelRule { fixed_percent: percent, ..Default::default() }
    }

    fn channel(device: &str, index: u8, kind: ChannelKind) -> ChannelState {
        // Like on a LINK hub, where the number says nothing.
        let key = if device == "b" { format!("chain-{index}") } else { index.to_string() };
        ChannelState { device_id: device.into(), index, key, kind, ..service::channel() }
    }

    /// Two controllers with a pump and three fans each.
    fn state() -> SystemState {
        let of = |device: &'static str| (0..4).map(move |i| channel(device, i, if i == 0 { ChannelKind::Pump } else { ChannelKind::Fan }));
        SystemState { channels: of("a").chain(of("b")).collect(), ..Default::default() }
    }

    fn profile(overrides: &[(&str, u8)]) -> CoolingProfile {
        CoolingProfile {
            pump: fixed(70),
            fans: fixed(40),
            overrides: overrides.iter().map(|(key, percent)| ((*key).to_string(), fixed(*percent))).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_group_comes_after_the_fan_itself_and_before_its_controller() {
        let mut all = profile(&[("a/1", 51), ("a", 53)]);
        all.groups = [("front".to_string(), fixed(61)), ("gone".into(), fixed(62))].into();
        let front =
            FanGroup { id: "front".into(), fans: vec!["a/1".into(), "a/2".into(), "b/chain-1".into(), "a/0".into()], ..Default::default() };
        spread(&mut all, std::slice::from_ref(&front));
        let config = nocue_core::config::NoCueConfig {
            cooling: nocue_core::config::CoolingConfig {
                profiles: vec![CoolingProfile { of_groups: Default::default(), ..all.clone() }],
                ..Default::default()
            },
            groups: vec![front],
            ..Default::default()
        };
        assert_eq!(config.with_group_rules().cooling.profiles[0], all, "as the service does it");
        let of = |device: &str, key: &str| {
            let kind = if key == "0" { ChannelKind::Pump } else { ChannelKind::Fan };
            let (origin, rule) = rule(&all, device, key, kind);
            (origin, rule.fixed_percent)
        };
        assert_eq!([of("a", "1"), of("a", "2"), of("a", "3")], [(Origin::Own, 51), (Origin::Group, 61), (Origin::Device, 53)]);
        assert_eq!(
            [of("b", "chain-1"), of("b", "chain-2"), of("a", "0")],
            [(Origin::Group, 61), (Origin::Common, 40), (Origin::Common, 70)]
        );
    }

    #[test]
    fn an_old_port_number_cannot_displace_a_group_curve_on_edit() {
        let mut old = profile(&[("2", 25)]);
        old.groups.insert("radiator".into(), fixed(77));
        let radiator = FanGroup { id: "radiator".into(), fans: vec!["a/2".into()], ..Default::default() };
        spread(&mut old, &[radiator]);
        let mut edited = old.clone();
        spell_out(&mut edited, Some(&state()));
        for c in state().channels.iter().filter(|c| c.index == 2) {
            let channel = CoolingChannel { index: c.index, key: c.key.clone(), kind: c.kind, name: String::new(), tells_duty: true };
            let actual = old.rule(&c.device_id, &channel);
            assert_eq!(rule(&edited, &c.device_id, &c.key, c.kind).1, actual);
            assert_eq!(edited.rule(&c.device_id, &channel), actual);
        }
        assert!(!edited.overrides.contains_key("a/2"));
        assert_eq!(edited.overrides["b/chain-2"].fixed_percent, 25);
    }

    #[test]
    fn the_closest_rule_counts_and_is_the_one_the_service_uses() {
        let old = profile(&[("a/1", 51), ("2", 52), ("a", 53), ("0", 54), ("b/chain-3", 55), ("a/2", 60), ("9", 56)]);
        let mut new = old.clone();
        spell_out(&mut new, Some(&state()));
        let expected = profile(&[("a/1", 51), ("b/chain-2", 52), ("a", 53), ("0", 54), ("b/chain-3", 55), ("a/2", 60), ("9", 56)]);
        assert_eq!(new, expected, "a number alone becomes a rule for each fan, and one without a fan waits for it");
        for (channel, (origin, percent)) in state().channels.iter().zip([
            (Origin::Common, 70),
            (Origin::Own, 51),
            (Origin::Own, 60),
            (Origin::Device, 53),
            (Origin::Common, 70),
            (Origin::Common, 40),
            (Origin::Own, 52),
            (Origin::Own, 55),
        ]) {
            let (found, rule) = rule(&new, &channel.device_id, &channel.key, channel.kind);
            assert_eq!((found, rule.fixed_percent), (origin, percent), "{}/{}", channel.device_id, channel.key);
            assert_eq!(has_own_rule(&new, channel), origin == Origin::Own);
            let theirs = CoolingChannel {
                index: channel.index,
                key: channel.key.clone(),
                kind: channel.kind,
                name: String::new(),
                tells_duty: true,
            };
            assert_eq!(rule, old.rule(&channel.device_id, &theirs), "nothing turns differently");
        }
        let mut unknown = old.clone();
        spell_out(&mut unknown, None);
        spell_out(&mut unknown, Some(&SystemState::default()));
        assert_eq!(unknown, old);
    }

    #[test]
    fn rules_without_a_fan_are_found() {
        let profile =
            profile(&[("a", 1), ("a/1", 1), ("2", 1), ("a/9", 1), ("b/1", 1), ("b/chain-1", 1), ("c", 1), ("c/1", 1), ("7", 1), ("0", 1)]);
        assert_eq!(absent_rules(&profile, &state()), ["0", "7", "a/9", "b/1", "c", "c/1"]);
    }

    #[test]
    fn a_key_belongs_to_its_device_only() {
        let zone_overrides = [("a/ring".to_string(), EffectSettings::default()), ("ab".into(), EffectSettings::default())].into();
        let config = LightingConfig { zone_overrides, ..Default::default() };
        assert_eq!(["a", "ab", "b"].map(|device| has_own_light(&config, device)), [true, true, false]);
        assert!(belongs_to("a/ring", "a") && belongs_to("a", "a") && !belongs_to("ab/ring", "a"));
    }
}
