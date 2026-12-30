// SPDX-License-Identifier: GPL-3.0-or-later
//! What is plugged in, the way the pages need it: which channel, light and sensor belong together, and to which controller.

use std::sync::Arc;

use nocue_core::{
    device::{ChannelKind, LedZone},
    sensor::{SensorInfo, ids},
    state::{ChannelState, DeviceKind, DeviceState, SystemState},
};

/// A report the way everything here goes by it: each device once, and what it measures by its own id.
///
/// Something with a screen, lights and a thermometer comes from three drivers, and is reported three times with the same id. And as long as
/// there is only one cooler, its sensors only have their plain names.
pub fn complete(state: Arc<SystemState>) -> Arc<SystemState> {
    let mut state = Arc::unwrap_or_clone(state);
    let mut devices: Vec<DeviceState> = Vec::with_capacity(state.devices.len());
    for device in std::mem::take(&mut state.devices) {
        match devices.iter_mut().find(|d| d.id == device.id) {
            Some(first) => join(first, device),
            None => devices.push(device),
        }
    }
    state.devices = devices;
    if let Some(cooler) = only_controller(&state).map(ToString::to_string) {
        let mut more = Vec::new();
        for sensor in &state.sensors {
            let Some(id) = sensor.id.strip_prefix(PLAIN).map(|part| format!("{cooler}/{part}")) else { continue };
            if state.sensors.iter().any(|s| s.id == id) {
                continue;
            }
            if let Some(value) = state.values.get(&sensor.id).copied() {
                state.values.insert(id.clone(), value);
            }
            more.push(SensorInfo::new(id, sensor.name.clone(), sensor.kind));
        }
        state.sensors.extend(more);
    }
    Arc::new(state)
}

/// What the ids of sensors begin with that belong to no cooler in particular.
pub const PLAIN: &str = "cooler.";

/// The only device that turns anything, if there is just one.
pub fn only_controller(state: &SystemState) -> Option<&str> {
    let first = state.channels.first()?.device_id.as_str();
    state.channels.iter().all(|c| c.device_id == first).then_some(first)
}

fn join(device: &mut DeviceState, more: DeviceState) {
    // What people would call it.
    let rank = |kind| match kind {
        DeviceKind::Cooler => 0,
        DeviceKind::Screen => 1,
        DeviceKind::Lights => 2,
        _ => 3,
    };
    if rank(more.kind) < rank(device.kind) {
        device.kind = more.kind;
    }
    device.parent = device.parent.take().or(more.parent);
    device.firmware = device.firmware.take().or(more.firmware);
    device.problem = device.problem.take().or(more.problem);
    device.cooling = device.cooling.or(more.cooling);
    device.connected |= more.connected;
    device.is_tested &= more.is_tested;
    device.needs_consent |= more.needs_consent;
    device.zones.extend(more.zones);
    let known: Vec<String> = device.options.iter().map(|o| o.id.clone()).collect();
    device.options.extend(more.options.into_iter().filter(|o| !known.contains(&o.id)));
    let known: Vec<String> = device.keys.iter().map(|k| k.id.clone()).collect();
    device.keys.extend(more.keys.into_iter().filter(|k| !known.contains(&k.id)));
}

/// Anything that turns fans or pumps, with what hangs on it.
pub struct Controller<'a> {
    pub id: &'a str,
    pub channels: Vec<&'a ChannelState>,
}

/// In the order the service reports them.
pub fn controllers(state: &SystemState) -> Vec<Controller<'_>> {
    let mut all: Vec<Controller<'_>> = Vec::new();
    for channel in &state.channels {
        match all.iter_mut().find(|c| c.id == channel.device_id) {
            Some(controller) => controller.channels.push(channel),
            None => all.push(Controller { id: &channel.device_id, channels: vec![channel] }),
        }
    }
    all
}

pub fn coolant_id(device: &str) -> String {
    format!("{device}/coolant")
}

/// Whether a sensor is some cooler's coolant, whichever.
pub fn is_coolant(sensor: &str) -> bool {
    sensor == ids::COOLANT || sensor.split_once('/').is_some_and(|(_, part)| part == "coolant")
}

/// The devices that measure a coolant of their own.
pub fn with_coolant(state: &SystemState) -> impl Iterator<Item = &str> {
    state.sensors.iter().filter_map(|s| s.id.split_once('/').filter(|(_, part)| *part == "coolant")).map(|(device, _)| device)
}

/// What a rule reads for a channel of this controller. The plain coolant is the controller's own, if it has any.
pub fn sensor_for<'a>(state: &SystemState, device: &str, sensor: &'a str) -> std::borrow::Cow<'a, str> {
    if sensor == ids::COOLANT && with_coolant(state).any(|id| id == device) { coolant_id(device).into() } else { sensor.into() }
}

/// The warmest coolant: it is the one closest to the limit. The one shown before stays until another is clearly warmer, so that two that
/// are nearly the same don't take turns.
pub fn warmest<'a>(state: &'a SystemState, before: Option<&str>) -> Option<&'a str> {
    const CLEARLY: f64 = 1.0;
    let read = |device: &str| state.values.get(&coolant_id(device)).copied();
    let warmest = with_coolant(state)
        .filter(|d| read(d).is_some())
        .max_by(|a, b| read(a).partial_cmp(&read(b)).unwrap_or(std::cmp::Ordering::Equal))?;
    let still =
        with_coolant(state).find(|d| Some(*d) == before).filter(|d| read(d).zip(read(warmest)).is_some_and(|(a, b)| b - a < CLEARLY));
    Some(still.unwrap_or(warmest))
}

/// The fan or pump that a light is in. On some hubs they share a key, and elsewhere the light is called after the number of the fan.
pub fn channel_with_light<'a>(state: &'a SystemState, device: &str, zone: &str) -> Option<&'a ChannelState> {
    let is_it = |c: &&ChannelState| match c.kind {
        _ if c.key == zone => true,
        ChannelKind::Pump => zone == "pump",
        ChannelKind::Fan => zone.strip_prefix("fan").is_some_and(|number| number.parse() == Ok(c.index)),
    };
    state.channels.iter().filter(|c| c.device_id == device).find(is_it)
}

/// The light in a fan or a pump, if it has one.
pub fn light_in<'a>(state: &'a SystemState, channel: &ChannelState) -> Option<&'a LedZone> {
    let device = state.devices.iter().find(|d| d.id == channel.device_id)?;
    device.zones.iter().find(|zone| channel_with_light(state, &device.id, &zone.id).is_some_and(|c| c.key == channel.key))
}

/// The screen that sits on the pump of this device: its own, one that hangs on it, or the only one there is.
pub fn screen_on<'a>(state: &'a SystemState, device: &str) -> Option<&'a DeviceState> {
    let connected: Vec<&DeviceState> = screens(state).filter(|d| d.connected).collect();
    let own = connected.iter().find(|d| d.id == device || d.parent.as_deref() == Some(device));
    own.copied().or(match connected.as_slice() {
        [only] if only.parent.is_none() => Some(only),
        _ => None,
    })
}

/// The fan or pump that a sensor of a device measures: "fan3.rpm", or the thermometer in a fan, "KEY-temperature".
pub fn channel_with_sensor<'a>(state: &'a SystemState, device: &str, part: &str) -> Option<&'a ChannelState> {
    let mut channels = state.channels.iter().filter(|c| c.device_id == device);
    if part == "pump.rpm" {
        return channels.find(|c| c.kind == ChannelKind::Pump);
    }
    let number = |kind: &str| part.strip_prefix(kind)?.strip_suffix(".rpm")?.parse::<u8>().ok();
    channels.find(|c| {
        let of_kind = if c.kind == ChannelKind::Pump { number("pump") } else { number("fan") };
        of_kind == Some(c.index) || !c.key.is_empty() && part.strip_prefix(c.key.as_str()).is_some_and(|rest| rest.starts_with('-'))
    })
}

/// Everything that a device measures, and what each of these is called on it: "coolant", "fan3.rpm".
pub fn sensors_of<'a>(state: &'a SystemState, device: &str) -> impl Iterator<Item = (&'a str, &'a SensorInfo)> {
    state.sensors.iter().filter_map(move |s| Some((s.id.split_once('/').filter(|(id, _)| *id == device)?.1, s)))
}

/// Told to turn, but it doesn't.
pub fn is_stuck(channel: &ChannelState) -> bool {
    channel.rpm == Some(0) && channel.duty.or(channel.target).is_some_and(|duty| duty > 0)
}

/// Whether there is a cooler, or one that ought to be there.
pub fn has_cooler(state: &SystemState) -> bool {
    !state.channels.is_empty() || state.devices.iter().any(|d| d.kind == DeviceKind::Cooler || d.cooling.is_some())
}

/// The pump screens, connected or not.
pub fn screens(state: &SystemState) -> impl Iterator<Item = &DeviceState> {
    state.devices.iter().filter(|d| d.kind == DeviceKind::Screen)
}

#[cfg(test)]
mod tests {
    use nocue_core::sensor::SensorKind;

    use super::*;
    use crate::demo::service;

    fn state(coolants: &[(&str, Option<f64>)], channels: &[(&str, u8)]) -> SystemState {
        SystemState {
            sensors: coolants.iter().map(|(device, _)| SensorInfo::new(coolant_id(device), "Coolant", SensorKind::Temperature)).collect(),
            values: coolants.iter().filter_map(|(device, value)| Some((coolant_id(device), (*value)?))).collect(),
            channels: channels
                .iter()
                .map(|(device, index)| ChannelState {
                    device_id: (*device).into(),
                    index: *index,
                    rpm: Some(0),
                    duty: Some(40),
                    ..service::channel()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn channels_are_grouped_by_what_they_hang_on() {
        let state = state(&[], &[("a", 0), ("b", 1), ("a", 1)]);
        let grouped: Vec<_> = controllers(&state).iter().map(|c| (c.id, c.channels.len())).collect();
        assert_eq!(grouped, [("a", 2), ("b", 1)]);
        assert!(controllers(&SystemState::default()).is_empty());
    }

    #[test]
    fn a_fan_its_light_and_its_sensors_are_found_together() {
        let mut state = state(&[], &[("a", 0), ("a", 3), ("b", 3)]);
        for (channel, key) in state.channels.iter_mut().zip(["0", "3", "0A1B"]) {
            channel.key = key.into();
            channel.kind = if channel.index == 0 { ChannelKind::Pump } else { ChannelKind::Fan };
        }
        let light = |device, zone| channel_with_light(&state, device, zone).map(|c| c.key.as_str());
        assert_eq!([light("a", "pump"), light("a", "fan3"), light("a", "fan4"), light("a", "logo")], [Some("0"), Some("3"), None, None]);
        assert_eq!([light("b", "0A1B"), light("b", "fan3"), light("b", "pump")], [Some("0A1B"), Some("0A1B"), None]);
        let sensor = |device, part| channel_with_sensor(&state, device, part).map(|c| c.key.as_str());
        assert_eq!([sensor("a", "pump.rpm"), sensor("a", "pump0.rpm"), sensor("a", "fan3.rpm")], [Some("0"), Some("0"), Some("3")]);
        assert_eq!([sensor("b", "0A1B-temperature"), sensor("b", "0A1B2-temperature"), sensor("b", "coolant")], [Some("0A1B"), None, None]);
    }

    #[test]
    fn a_device_with_several_drivers_is_one_device() {
        let of = |id: &str, kind| DeviceState { id: id.into(), kind, ..service::device() };
        let zone = service::zone("block", "Block", nocue_core::device::LedShape::Ring, 0, 24);
        let lights = DeviceState { zones: vec![zone], is_tested: false, ..of("xc7", DeviceKind::Lights) };
        let screen = DeviceState { firmware: Some("1.0".into()), ..of("xc7", DeviceKind::Screen) };
        let meter = DeviceState { connected: false, problem: Some("It doesn't answer.".into()), ..of("xc7", DeviceKind::Accessory) };
        let state = |devices| Arc::new(SystemState { devices, ..Default::default() });
        let all = complete(state(vec![of("hub", DeviceKind::Cooler), lights, screen, meter]));
        let [_, block] = all.devices.as_slice() else { panic!("{:?}", all.devices) };
        assert_eq!((block.kind, block.zones.len(), block.firmware.as_deref()), (DeviceKind::Screen, 1, Some("1.0")));
        assert_eq!((block.connected, block.is_tested, block.problem.as_deref()), (true, false, Some("It doesn't answer.")));
        assert_eq!(screens(&all).count(), 1);
    }

    #[test]
    fn plain_sensors_are_those_of_the_only_cooler() {
        let mut state = state(&[], &[("a", 1)]);
        state.sensors =
            [ids::COOLANT, ids::CPU_LOAD, "cooler.fan1.rpm", "block/coolant"].map(|id| SensorInfo::new(id, id, SensorKind::Speed)).into();
        state.values = [(ids::COOLANT.to_string(), 31.0), ("block/coolant".into(), 30.0)].into();
        let parts = |state: &SystemState, device| sensors_of(state, device).map(|(part, _)| part.to_string()).collect::<Vec<_>>();
        let one = complete(Arc::new(state.clone()));
        assert_eq!((parts(&one, "a"), parts(&one, "block")), (vec!["coolant".to_string(), "fan1.rpm".into()], vec!["coolant".to_string()]));
        // The cooler takes part in the comparison with the thermometer of a block.
        assert_eq!((warmest(&one, None), one.values.get("a/coolant")), (Some("a"), Some(&31.0)));
        assert_eq!(complete(one.clone()), one, "nothing is there twice");
        // As soon as there are two, nobody knows here whose the plain ones are, and the service sends the others.
        state.channels.push(ChannelState { device_id: "b".into(), ..service::channel() });
        assert_eq!(parts(&complete(Arc::new(state)), "a"), [""; 0]);
    }

    #[test]
    fn a_fan_follows_the_coolant_of_its_own_cooler() {
        let state = state(&[("a", Some(30.0))], &[]);
        assert_eq!(sensor_for(&state, "a", ids::COOLANT), "a/coolant");
        assert_eq!(sensor_for(&state, "b", ids::COOLANT), ids::COOLANT, "this one has none");
        assert_eq!(sensor_for(&state, "a", ids::CPU_TEMPERATURE), ids::CPU_TEMPERATURE);
        assert!(is_coolant("a/coolant") && is_coolant(ids::COOLANT) && !is_coolant("a/probe") && !is_coolant("coolant"));
    }

    #[test]
    fn the_warmest_coolant_matters_and_equals_do_not_take_turns() {
        let warm = |a, b| state(&[("a", a), ("b", b)], &[]);
        assert_eq!(warmest(&warm(Some(30.0), Some(31.0)), None), Some("b"));
        assert_eq!(warmest(&warm(Some(30.5), Some(30.4)), Some("b")), Some("b"), "nearly the same");
        assert_eq!(warmest(&warm(Some(32.0), Some(30.4)), Some("b")), Some("a"));
        assert_eq!(warmest(&warm(None, Some(30.4)), Some("a")), Some("b"), "no reading");
        assert_eq!(warmest(&warm(None, None), Some("a")), None);
    }

    #[test]
    fn a_fan_that_should_turn_but_does_not_is_stuck() {
        let mut channel = state(&[], &[("a", 1)]).channels.remove(0);
        assert!(is_stuck(&channel));
        channel.duty = Some(0);
        assert!(!is_stuck(&channel));
        (channel.duty, channel.rpm) = (Some(40), None);
        assert!(!is_stuck(&channel), "nobody knows");
    }
}
