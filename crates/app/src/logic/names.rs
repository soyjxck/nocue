// SPDX-License-Identifier: GPL-3.0-or-later
//! Everyday names for devices, their parts and their sensors. What the user calls something comes first, and anything unknown keeps the
//! name that the service gave it.

use std::collections::BTreeMap;

use nocue_core::{
    config::DeviceConfig,
    device::LedZone,
    sensor::{SensorInfo, SensorKind, ids},
    state::{DeviceKind, DeviceState, SystemState},
};

use super::hardware;

#[derive(Clone, Copy, Default)]
pub struct Names<'a> {
    pub own: Option<&'a BTreeMap<String, DeviceConfig>>,
    pub hardware: Option<&'a SystemState>,
}

impl Names<'_> {
    pub fn device(&self, id: &str) -> String {
        if let Some(name) = self.own(id).and_then(|own| own.name.clone()) {
            return name;
        }
        match self.hardware.and_then(|h| h.devices.iter().find(|d| d.id == id)) {
            Some(device) => model(device),
            // It isn't there now. Its id begins with what it is, for example "commander-pro:0123".
            None => everyday(id.split(':').next().unwrap_or(id)),
        }
    }

    /// `key` is that of the channel.
    pub fn channel(&self, device: &str, key: &str) -> String {
        if let Some(name) = self.part(device, key) {
            return name;
        }
        let channels = || self.hardware.into_iter().flat_map(|h| &h.channels).filter(|c| c.device_id == device);
        match channels().find(|c| c.key == key) {
            Some(channel) => told_apart(&channel.name, channels().map(|c| (c.name.as_str(), c.key == key))),
            // A number says something about a fan that isn't there now. Anything else means nothing to anybody.
            None => {
                let Ok(index) = key.parse::<u8>() else { return "A fan".into() };
                // These two controllers share their id prefix with coolers whose channel zero is a pump.
                let controller = self.hardware.and_then(|h| h.devices.iter().find(|d| d.id == device));
                let zero_based = match controller {
                    Some(d) => matches!(d.name.as_str(), "COMMANDER CORE XT" | "COMMANDER DUO"),
                    None => {
                        device.starts_with("commander-core:")
                            && self.own(device).is_some_and(|d| d.options.contains_key(&format!("port{}.kind", u16::from(index) + 1)))
                    }
                };
                format!("Fan {}", u16::from(index) + u16::from(zero_based))
            }
        }
    }

    pub fn zone(&self, device: &str, zone: &LedZone) -> String {
        if let Some(name) = self.part(device, &zone.id) {
            return name;
        }
        // A fan and the lights in it are one thing.
        let channel = |id: &str| self.hardware.and_then(|h| hardware::channel_with_light(h, device, id));
        if let Some(channel) = channel(&zone.id) {
            return self.channel(device, &channel.key);
        }
        let number = zone.name.strip_prefix("DIMM ").and_then(|rest| rest.split_whitespace().next());
        if let Some(number) = number {
            return format!("Memory {number}");
        }
        let zones = self.hardware.into_iter().flat_map(|h| &h.devices).filter(|d| d.id == device).flat_map(|d| &d.zones);
        told_apart(&zone.name, zones.filter(|z| channel(&z.id).is_none()).map(|z| (z.name.as_str(), z.id == zone.id)))
    }

    /// With the device in front when several have the same.
    pub fn sensor(&self, id: &str) -> String {
        let known = self.hardware.map_or(&[][..], |h| &h.sensors);
        let info = known.iter().find(|s| s.id == id);
        if let Some((device, part)) = id.split_once('/') {
            return match info {
                Some(info) => format!("{}: {}", self.device(device), self.measurement(device, info)),
                None => format!("{} {part}", self.device(device)),
            };
        }
        match id {
            ids::COOLANT => "Coolant".into(),
            ids::COOLER_PROBE => "Extra probe".into(),
            ids::CPU_TEMPERATURE => "CPU".into(),
            ids::CPU_LOAD => "CPU load".into(),
            ids::GPU_TEMPERATURE => "GPU".into(),
            ids::GPU_LOAD => "GPU load".into(),
            ids::GPU_POWER => "GPU power".into(),
            ids::MEMORY_LOAD => "Memory in use".into(),
            _ => match info {
                // What is plain belongs to the first cooler.
                Some(info) => self.measurement(self.first_cooler().unwrap_or_default(), info),
                None if id == ids::PUMP_RPM => "Pump speed".into(),
                None => id.into(),
            },
        }
    }

    /// The same for the rule of a fan. With several controllers, each fan means the coolant of its own.
    pub fn sensor_of_fans(&self, id: &str) -> String {
        if id == ids::COOLANT && self.hardware.is_some_and(|h| hardware::only_controller(h).is_none() && !h.channels.is_empty()) {
            return "Own coolant".into();
        }
        self.sensor(id)
    }

    /// What a sensor of a device measures, without saying which device.
    pub fn measurement(&self, device: &str, info: &SensorInfo) -> String {
        let part = info.id.split_once('/').map_or(info.id.strip_prefix(hardware::PLAIN), |(_, part)| Some(part));
        let channel = part.and_then(|part| hardware::channel_with_sensor(self.hardware?, device, part));
        let name = channel.map(|c| self.channel(device, &c.key));
        match (name, channel) {
            (Some(name), Some(channel)) if info.kind != SensorKind::Speed => {
                // It is called after its model, as the fan is.
                format!("{name}{}", info.name.strip_prefix(&channel.name).unwrap_or(" temperature"))
            }
            (name, _) if info.kind == SensorKind::Speed => {
                let part = name.as_deref().unwrap_or(&info.name);
                if part.ends_with(" speed") { part.into() } else { format!("{part} speed") }
            }
            _ => info.name.clone(),
        }
    }

    fn first_cooler(&self) -> Option<&str> {
        self.hardware?.channels.first().map(|c| c.device_id.as_str())
    }

    fn own(&self, id: &str) -> Option<&DeviceConfig> {
        self.own?.get(id)
    }

    fn part(&self, device: &str, part: &str) -> Option<String> {
        self.own(device)?.parts.get(part).cloned()
    }
}

/// Things of one model have the same name. Then a number tells them apart. The list holds the names of all of them, and which one it is.
fn told_apart<'a>(name: &str, all: impl Iterator<Item = (&'a str, bool)>) -> String {
    let same: Vec<bool> = all.filter(|(other, _)| *other == name).map(|(_, is_it)| is_it).collect();
    match same.iter().position(|is_it| *is_it) {
        Some(place) if same.len() > 1 => format!("{name} {}", place + 1),
        _ => name.into(),
    }
}

/// What the device calls itself. One that was never found is reported by its family, which can look like "corsair-memory".
pub fn model(device: &DeviceState) -> String {
    everyday(&device.name)
}

fn everyday(name: &str) -> String {
    // A real name is written the way it is on purpose, such as "iCUE LINK". The name of a family is all lower case.
    if name.chars().any(char::is_uppercase) {
        return name.trim().into();
    }
    let name = name.replace('-', " ");
    let mut letters = name.trim().chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => "Unknown device".into(),
    }
}

pub fn kind(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Cooler => "Cooling",
        DeviceKind::Lights => "Lights",
        DeviceKind::Screen => "Screen",
        DeviceKind::PowerSupply => "Power supply",
        DeviceKind::Keyboard => "Keyboard",
        DeviceKind::Mouse => "Mouse",
        DeviceKind::Headset => "Headset",
        DeviceKind::Accessory => "Accessory",
    }
}

/// "1 fan" or "3 fans".
pub fn count(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

/// "Fan 1", "Fan 1 and Fan 2", or "Fan 1, Fan 2 and 3 more".
pub fn list(names: &[String]) -> String {
    match names {
        [one, two, rest @ ..] if rest.len() > 1 => format!("{one}, {two} and {} more", rest.len()),
        _ => list_all(names),
    }
}

/// The same with every one of them.
pub fn list_all(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use nocue_core::{device::LedShape, state::ChannelState};

    use super::*;
    use crate::demo;

    fn led_zone(name: &str) -> LedZone {
        demo::service::zone("z", name, LedShape::Strip, 0, 10)
    }

    fn found(id: &str, name: &str) -> DeviceState {
        DeviceState { id: id.into(), name: name.into(), ..demo::service::device() }
    }

    fn channel(device: &str, index: u8) -> ChannelState {
        ChannelState { device_id: device.into(), index, key: index.to_string(), name: format!("Fan {index}"), ..demo::service::channel() }
    }

    #[test]
    fn devices_and_parts_have_everyday_names() {
        let state = SystemState {
            devices: vec![found("a:1", "corsair-memory"), found("b:1", " "), found("c:1", "iCUE LINK System Hub")],
            channels: vec![channel("a:1", 3)],
            ..Default::default()
        };
        let names = Names { own: None, hardware: Some(&state) };
        assert_eq!((names.device("a:1").as_str(), names.device("b:1").as_str()), ("Corsair memory", "Unknown device"));
        assert_eq!(names.device("c:1"), "iCUE LINK System Hub");
        assert_eq!(names.device("commander-pro:0123"), "Commander pro", "one that isn't there now");
        let zones = ["DIMM 2", "DIMM 4 · Vengeance RGB DDR5", "é"].map(|name| names.zone("a:1", &led_zone(name)));
        assert_eq!(zones, ["Memory 2", "Memory 4", "é"]);
        assert_eq!(["3", "9", "chain-7"].map(|key| names.channel("a:1", key)), ["Fan 3", "Fan 9", "A fan"]);
    }

    #[test]
    fn missing_fans_use_the_printed_port_even_on_a_renamed_controller() {
        let xt = "commander-core:XT";
        let state = SystemState {
            devices: vec![
                found(xt, "COMMANDER CORE XT"),
                found("commander-core:DUO", "COMMANDER DUO"),
                found("commander-core:AIO", "H150i ELITE LCD"),
                found("commander-pro:PRO", "COMMANDER PRO"),
            ],
            ..Default::default()
        };
        let mut config = DeviceConfig { name: Some("Case".into()), parts: [("0".into(), "Front".into())].into(), ..Default::default() };
        config.options.insert("port3.kind".into(), nocue_core::option::OptionValue::Choice("fan".into()));
        let own = [(xt.to_string(), config)].into();
        let names = Names { own: Some(&own), hardware: Some(&state) };
        assert_eq!(names.channel(xt, "2"), "Fan 3");
        assert_eq!(names.channel(xt, "0"), "Front");
        assert_eq!(names.channel("commander-core:DUO", "0"), "Fan 1");
        assert_eq!(names.channel("commander-core:AIO", "2"), "Fan 2");
        assert_eq!(names.channel("commander-pro:PRO", "2"), "Fan 2");
        assert_eq!(Names { hardware: None, ..names }.channel(xt, "2"), "Fan 3");
    }

    #[test]
    fn the_users_own_names_come_first() {
        let own = DeviceConfig {
            name: Some("Top radiator".into()),
            parts: [("3".into(), "Front left".into()), ("z".into(), "Glow".into())].into(),
            ..Default::default()
        };
        let state = SystemState { devices: vec![found("a:1", "Hub")], channels: vec![channel("a:1", 3)], ..Default::default() };
        let own = [("a:1".to_string(), own)].into();
        let names = Names { own: Some(&own), hardware: Some(&state) };
        assert_eq!(names.device("a:1"), "Top radiator");
        assert_eq!((names.channel("a:1", "3").as_str(), names.zone("a:1", &led_zone("Strip")).as_str()), ("Front left", "Glow"));
    }

    /// A LINK hub calls all its fans "QX RGB", and has the same key for a fan and the lights in it.
    #[test]
    fn a_number_tells_things_of_the_same_model_apart() {
        let fan = |key: &str, index, name: &str| ChannelState { key: key.into(), name: name.into(), ..channel("hub", index) };
        let zones = ["A", "B", "C"].map(|id| LedZone { id: id.into(), ..led_zone("QX RGB") });
        let strips = ["port1.1", "port1.2"].map(|id| LedZone { id: id.into(), ..led_zone("Strip") });
        let mut state = SystemState {
            devices: vec![DeviceState { zones: zones.iter().chain(&strips).cloned().collect(), ..found("hub", "Hub") }],
            channels: vec![fan("A", 1, "QX RGB"), fan("X", 2, "H150i"), fan("B", 3, "QX RGB"), fan("C", 4, "QX RGB")],
            sensors: vec![
                SensorInfo::new("hub/fan3.rpm", "QX RGB", SensorKind::Speed),
                SensorInfo::new("hub/C-temperature", "QX RGB temperature", SensorKind::Temperature),
            ],
            ..Default::default()
        };
        let names = Names { own: None, hardware: Some(&state) };
        assert_eq!(["A", "X", "B", "C"].map(|key| names.channel("hub", key)), ["QX RGB 1", "H150i", "QX RGB 2", "QX RGB 3"]);
        assert_eq!(zones.each_ref().map(|z| names.zone("hub", z)), ["QX RGB 1", "QX RGB 2", "QX RGB 3"]);
        assert_eq!(strips.each_ref().map(|z| names.zone("hub", z)), ["Strip 1", "Strip 2"]);
        assert_eq!(names.sensor("hub/fan3.rpm"), "Hub: QX RGB 2 speed");
        assert_eq!(names.sensor("hub/C-temperature"), "Hub: QX RGB 3 temperature");
        // What the user calls the fan goes for all of it.
        let own = [("hub".to_string(), DeviceConfig { parts: [("C".into(), "Top".into())].into(), ..Default::default() })].into();
        let names = Names { own: Some(&own), hardware: Some(&state) };
        assert_eq!((names.zone("hub", &zones[2]), names.sensor("hub/C-temperature")), ("Top".into(), "Hub: Top temperature".into()));
        state.channels.truncate(2);
        assert_eq!(Names { own: None, hardware: Some(&state) }.channel("hub", "A"), "QX RGB", "the only one needs no number");
    }

    #[test]
    fn sensors_say_whose_they_are() {
        let mut state = SystemState {
            devices: vec![found("a:1", "Hub"), found("b:1", "Commander")],
            channels: vec![channel("a:1", 3)],
            sensors: vec![
                SensorInfo::new(ids::COOLANT, "Coolant", SensorKind::Temperature),
                SensorInfo::new("a:1/coolant", "Coolant", SensorKind::Temperature),
                SensorInfo::new("a:1/fan3.rpm", "Fan 3", SensorKind::Speed),
                SensorInfo::new("cooler.fan3.rpm", "Fan 3", SensorKind::Speed),
                SensorInfo::new("disk", "Disk", SensorKind::Temperature),
            ],
            ..Default::default()
        };
        let own = [("a:1".to_string(), DeviceConfig { parts: [("3".into(), "Front".into())].into(), ..Default::default() })].into();
        fn sensor(own: &BTreeMap<String, DeviceConfig>, state: &SystemState, id: &str) -> String {
            Names { own: Some(own), hardware: Some(state) }.sensor(id)
        }
        for (id, name) in [
            (ids::COOLANT, "Coolant"),
            (ids::CPU_TEMPERATURE, "CPU"),
            ("cooler.fan3.rpm", "Front speed"),
            ("disk", "Disk"),
            ("gone", "gone"),
            ("a:1/coolant", "Hub: Coolant"),
            ("a:1/fan3.rpm", "Hub: Front speed"),
            ("c:9/probe", "C probe"),
        ] {
            assert_eq!(sensor(&own, &state, id), name);
        }
        // With two of them, the plain one is that of the cooler a fan hangs on.
        state.channels.push(channel("b:1", 1));
        let names = Names { own: Some(&own), hardware: Some(&state) };
        assert_eq!((names.sensor_of_fans(ids::COOLANT), names.sensor(ids::COOLANT)), ("Own coolant".into(), "Coolant".into()));
        assert_eq!(names.sensor_of_fans("disk"), "Disk");
    }

    #[test]
    fn long_lists_are_cut_short() {
        let names = |count: usize| (1..=count).map(|i| i.to_string()).collect::<Vec<_>>();
        let lists = [0, 1, 2, 3, 5].map(|count| list(&names(count)));
        assert_eq!(lists, ["", "1", "1 and 2", "1, 2 and 3", "1, 2 and 3 more"]);
        assert_eq!(list_all(&names(5)), "1, 2, 3, 4 and 5");
    }
}
