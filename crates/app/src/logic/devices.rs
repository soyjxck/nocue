// SPDX-License-Identifier: GPL-3.0-or-later
//! What there is to say about a device: what it is, how it is, what is wrong with it, what hangs on it, and what its options mean in words.

use nocue_core::{
    config::DeviceConfig,
    option::{OptionKind, OptionValue},
    state::{DeviceKind, DeviceState, SystemState},
};

use super::{
    advice::{self, Message, Mood},
    colors, hardware,
    names::{self, Names},
    session::Session,
    units,
};

/// By what they are, and each of them followed by what hangs on it.
pub fn sorted(hardware: &SystemState) -> Vec<(&DeviceState, bool)> {
    let is_there = |id: &str| hardware.devices.iter().any(|d| d.id == id);
    let mut heads: Vec<&DeviceState> = hardware.devices.iter().filter(|d| d.parent.as_deref().is_none_or(|p| !is_there(p))).collect();
    heads.sort_by_key(|d| d.kind as u8);
    let mut all: Vec<(&DeviceState, bool)> = Vec::with_capacity(hardware.devices.len());
    for head in heads {
        all.push((head, false));
        all.extend(hardware.devices.iter().filter(|d| d.parent.as_ref() == Some(&head.id)).map(|d| (d, true)));
    }
    // Whatever hangs on something that itself hangs on something.
    for device in &hardware.devices {
        if all.iter().all(|(other, _)| other.id != device.id) {
            all.push((device, true));
        }
    }
    all
}

pub fn is_cooler(device: &DeviceState) -> bool {
    device.kind == DeviceKind::Cooler || device.cooling.is_some()
}

/// What is plugged in as well, and has to wait for a later version. Empty if there is nothing.
pub fn strangers(hardware: &SystemState) -> String {
    let mut names: Vec<String> = Vec::new();
    for stranger in &hardware.strangers {
        if !names.contains(&stranger.name) {
            names.push(stranger.name.clone());
        }
    }
    let also = if hardware.devices.is_empty() { "" } else { "also " };
    let (these, them) = if names.len() == 1 { ("this", "it") } else { ("these", "them") };
    match names.as_slice() {
        [] => String::new(),
        names => format!("noCUE has {also}found {these}, but can't control {them} yet: {}.", names::list_all(names)),
    }
}

/// How a device is, in the list.
pub fn status(device: &DeviceState, own: Option<&DeviceConfig>) -> String {
    let problem = device.problem.as_deref();
    match (problem, device.firmware.as_deref().filter(|f| !f.is_empty())) {
        _ if device.needs_consent => "Waits for you to say whether noCUE may control it".into(),
        _ if !device.connected => format!("Not found. {}", problem.unwrap_or_default()).trim_end().into(),
        (Some(problem), _) => problem.into(),
        _ if is_cooler(device) && own.and_then(|own| own.control) == Some(false) => "Connected, and left alone as you wished".into(),
        (None, Some(firmware)) => format!("Connected, firmware {firmware}"),
        (None, None) => "Connected".into(),
    }
}

/// What it is, in one line below its name.
pub fn facts(device: Option<&DeviceState>, own: Option<&DeviceConfig>, names: Names<'_>) -> String {
    let Some(device) = device else { return "Not here now. Its name and settings wait for it.".into() };
    let model = own.filter(|own| own.name.is_some()).map(|_| names::model(device));
    let firmware = device.firmware.as_ref().filter(|f| !f.is_empty()).map(|f| format!("Firmware {f}"));
    let connection = match &device.parent {
        _ if !device.connected => "Not found".into(),
        Some(parent) => format!("Connected through {}", names.device(parent)),
        None => "Connected".into(),
    };
    [Some(names::kind(device.kind).into()), model, firmware, Some(connection)].into_iter().flatten().collect::<Vec<String>>().join("  ·  ")
}

/// The question whether noCUE may control it, and then everything that is wrong with it.
pub fn messages(session: &Session, device: &DeviceState) -> Vec<Message> {
    // Whose it is needs no saying here.
    let nobody = Names::default();
    let mut messages: Vec<Message> = Vec::new();
    if device.needs_consent {
        messages.push(advice::consent(&device.id, session.names()));
    }
    let alerts = session.state().into_iter().flat_map(|s| &s.alerts).filter(|a| a.device_id.as_ref() == Some(&device.id));
    messages.extend(alerts.map(|alert| advice::explain(alert, nobody)));
    let problem = device.problem.as_deref();
    if !device.connected {
        messages.push(Message {
            mood: Mood::Warning,
            title: "It isn't connected".into(),
            text: problem.unwrap_or("Check its cable. noCUE finds it again by itself.").into(),
            ..Default::default()
        });
    } else if let Some(problem) = problem.filter(|_| messages.is_empty()) {
        messages.push(Message {
            mood: Mood::Warning,
            title: "Something is wrong with it".into(),
            text: problem.into(),
            ..Default::default()
        });
    }
    messages
}

/// Something on a device that can have a name: a fan, its lights, or both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub channel: Option<String>,
    pub zone: Option<String>,
}

impl Part {
    /// Gives it a name, or takes it back. What it is called without one needs no setting.
    pub fn rename(&self, config: &mut DeviceConfig, name: Option<&str>, usual: &str) {
        for key in self.channel.iter().chain(&self.zone) {
            match name.filter(|name| *name != usual) {
                Some(name) => config.parts.insert(key.clone(), name.into()),
                None => config.parts.remove(key),
            };
        }
    }

    pub fn name(&self, names: Names<'_>, device: &str) -> String {
        if let Some(key) = &self.channel {
            return names.channel(device, key);
        }
        let zones = names.hardware.and_then(|h| h.devices.iter().find(|d| d.id == device)).map_or(&[][..], |d| &d.zones);
        let zone = self.zone.as_ref().and_then(|id| zones.iter().find(|z| z.id == *id));
        zone.map(|zone| names.zone(device, zone)).unwrap_or_default()
    }
}

/// Every fan and every light. A fan and the lights in it are one part.
pub fn parts(device: &DeviceState, hardware: &SystemState) -> Vec<Part> {
    let channel = |zone: &str| hardware::channel_with_light(hardware, &device.id, zone).map(|c| &c.key);
    let light = |key: &String| device.zones.iter().find(|z| channel(&z.id) == Some(key)).map(|z| z.id.clone());
    let turning = hardware.channels.iter().filter(|c| c.device_id == device.id);
    let turning = turning.map(|c| Part { channel: Some(c.key.clone()), zone: light(&c.key) });
    let rest = device.zones.iter().filter(|z| channel(&z.id).is_none());
    turning.chain(rest.map(|z| Part { channel: None, zone: Some(z.id.clone()) })).collect()
}

/// For the button that goes back to it.
pub fn in_words(kind: &OptionKind, value: &OptionValue) -> String {
    match (kind, value) {
        (_, OptionValue::Switch(on)) => if *on { "on" } else { "off" }.into(),
        (OptionKind::Choice(all), OptionValue::Choice(id)) => all.iter().find(|c| c.id == *id).map_or(id, |c| &c.name).clone(),
        (_, OptionValue::Choice(id)) => id.clone(),
        (OptionKind::Number { unit, .. }, OptionValue::Number(number)) => {
            let space = if unit.is_empty() || unit == "%" { "" } else { " " };
            format!("{}{space}{unit}", units::number(f64::from(*number), 0))
        }
        (_, OptionValue::Number(number)) => units::number(f64::from(*number), 0),
        (_, OptionValue::Color(color)) => colors::name(*color).to_lowercase(),
    }
}

#[cfg(test)]
mod tests {
    use nocue_core::{
        color::Rgb,
        device::{ChannelKind, LedShape},
        option::Choice,
        state::{ChannelState, Stranger},
    };

    use super::*;
    use crate::demo::service::{channel, device, zone};

    fn named(id: &str, kind: DeviceKind, parent: Option<&str>) -> DeviceState {
        DeviceState { id: id.into(), name: id.into(), kind, parent: parent.map(Into::into), ..device() }
    }

    #[test]
    fn devices_stand_with_what_hangs_on_them_and_none_gets_lost() {
        use DeviceKind::{Cooler, Lights, Mouse, Screen};
        let devices = vec![
            named("mouse", Mouse, Some("receiver")),
            named("lights", Lights, None),
            named("screen", Screen, Some("hub")),
            named("hub", Cooler, None),
            // Something on something that itself hangs on something, and two that claim to hang on each other.
            named("deep", Lights, Some("screen")),
            named("a", Lights, Some("b")),
            named("b", Lights, Some("a")),
        ];
        let hardware = SystemState { devices, ..Default::default() };
        let order: Vec<_> = sorted(&hardware).into_iter().map(|(d, is_child)| (d.id.as_str(), is_child)).collect();
        // The receiver isn't there, so the mouse stands for itself.
        let expected = [("hub", false), ("screen", true), ("lights", false), ("mouse", false), ("deep", true), ("a", true), ("b", true)];
        assert_eq!(order, expected);
    }

    #[test]
    fn what_has_to_wait_is_named() {
        let say = |devices: &[&str], names: &[&str]| {
            let strangers = names.iter().map(|name| Stranger { kind: None, name: (*name).into() }).collect();
            let devices = devices.iter().map(|id| named(id, DeviceKind::Lights, None)).collect();
            super::strangers(&SystemState { devices, strangers, ..Default::default() })
        };
        assert_eq!(say(&["a"], &[]), "");
        assert_eq!(say(&["a"], &["K70 RGB"]), "noCUE has also found this, but can't control it yet: K70 RGB.");
        assert_eq!(say(&["a"], &["A", "B", "C", "D", "B"]), "noCUE has also found these, but can't control them yet: A, B, C and D.");
        assert_eq!(say(&[], &["A", "B"]), "noCUE has found these, but can't control them yet: A and B.");
    }

    #[test]
    fn the_status_says_what_matters_most() {
        let own = |control| DeviceConfig { control, ..Default::default() };
        let cooler = || DeviceState { firmware: Some("1.2".into()), ..named("hub", DeviceKind::Cooler, None) };
        assert_eq!(status(&cooler(), None), "Connected, firmware 1.2");
        assert_eq!(status(&cooler(), Some(&own(Some(true)))), "Connected, firmware 1.2");
        assert_eq!(status(&cooler(), Some(&own(Some(false)))), "Connected, and left alone as you wished");
        assert!(status(&DeviceState { needs_consent: true, ..cooler() }, None).starts_with("Waits for you"));
        let problem = Some("Check the cable.".to_string());
        assert_eq!(status(&DeviceState { problem: problem.clone(), ..cooler() }, None), "Check the cable.");
        assert_eq!(status(&DeviceState { problem, connected: false, ..cooler() }, None), "Not found. Check the cable.");
        assert_eq!(status(&DeviceState { connected: false, ..cooler() }, None), "Not found.");
        assert_eq!(status(&DeviceState { firmware: Some(String::new()), ..cooler() }, None), "Connected");
    }

    #[test]
    fn a_fan_and_its_lights_are_one_part_with_one_name() {
        let fan = |index: u8, key: &str, kind| ChannelState { device_id: "hub".into(), index, key: key.into(), kind, ..channel() };
        let zones =
            vec![zone("pump", "", LedShape::Ring, 0, 8), zone("0A1B", "", LedShape::Ring, 8, 8), zone("logo", "", LedShape::Dot, 16, 1)];
        let hub = DeviceState { zones, ..named("hub", DeviceKind::Cooler, None) };
        let channels = vec![fan(0, "0", ChannelKind::Pump), fan(1, "0A1B", ChannelKind::Fan), fan(2, "2", ChannelKind::Fan)];
        let parts = parts(&hub, &SystemState { channels, ..Default::default() });
        let of = |channel: Option<&str>, zone: Option<&str>| Part { channel: channel.map(Into::into), zone: zone.map(Into::into) };
        assert_eq!(parts, [of(Some("0"), Some("pump")), of(Some("0A1B"), Some("0A1B")), of(Some("2"), None), of(None, Some("logo"))]);

        let mut config = DeviceConfig::default();
        parts[0].rename(&mut config, Some("Heart"), "Pump");
        assert_eq!(config.parts, [("0".to_string(), "Heart".to_string()), ("pump".into(), "Heart".into())].into());
        parts[0].rename(&mut config, Some("Pump"), "Pump");
        assert!(config.parts.is_empty(), "its usual name needs no setting");
        parts[1].rename(&mut config, Some("Top"), "Fan 1");
        parts[1].rename(&mut config, None, "Fan 1");
        assert!(config.parts.is_empty());
    }

    #[test]
    fn values_are_said_in_words() {
        let number = |unit: &str| OptionKind::Number { min: 0, max: 18_000, step: 50, unit: unit.into() };
        let choices = OptionKind::Choice(vec![Choice { id: "low".into(), name: "Early".into() }]);
        for (kind, value, words) in [
            (number("DPI"), OptionValue::Number(1600), "1,600 DPI"),
            (number("%"), OptionValue::Number(50), "50%"),
            (number(""), OptionValue::Number(3), "3"),
            (OptionKind::Switch, OptionValue::Switch(true), "on"),
            (choices.clone(), OptionValue::Choice("low".into()), "Early"),
            (choices, OptionValue::Choice("gone".into()), "gone"),
            (OptionKind::Color, OptionValue::Color(Rgb::WHITE), "white"),
        ] {
            assert_eq!(in_words(&kind, &value), words);
        }
    }
}
