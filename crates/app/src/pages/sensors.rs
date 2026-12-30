// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{
    sensor::{SensorInfo, SensorKind, ids},
    state::SystemState,
};
use nocue_window::Choice;

use crate::{
    logic::{hardware, session::Session, units},
    rows::choice,
};

/// Who goes by the sensor.
#[derive(Clone, Copy)]
pub enum Reader<'a> {
    /// The fans of one controller, or of all. The plain coolant is that of their own controller, if it has any.
    Fans(Option<&'a str>),
    /// A light or a screen.
    Other,
}

/// The sensors that make sense here, coolant first, with what they read right now. The one in use stays in the list even when it is
/// gone, so that it's clear what is missing.
pub fn list(session: &Session, is_usable: impl Fn(&SensorInfo) -> bool, in_use: &str, reader: Reader<'_>) -> Vec<Choice> {
    let nothing = SystemState::default();
    let hardware = session.hardware().unwrap_or(&nothing);
    let mut sensors: Vec<&SensorInfo> =
        hardware.sensors.iter().filter(|s| is_usable(s) && (s.id == in_use || !is_repeated(s, hardware))).collect();
    sensors.sort_by_key(|s| (order(s.kind), s.id != ids::COOLANT, !hardware::is_coolant(&s.id)));
    let missing = SensorInfo::new(in_use, in_use, SensorKind::Temperature);
    if !in_use.is_empty() && sensors.iter().all(|s| s.id != in_use) {
        sensors.push(&missing);
    }
    let names = session.names();
    let read = |sensor: &SensorInfo| {
        let id = match reader {
            Reader::Fans(Some(device)) => hardware::sensor_for(hardware, device, &sensor.id),
            _ => sensor.id.as_str().into(),
        };
        match session.state().and_then(|s| s.values.get(&*id)) {
            Some(value) => units::reading(&id, *value, sensor.kind, session.fahrenheit()),
            None => "no reading".into(),
        }
    };
    let name = |id: &str| if matches!(reader, Reader::Fans(_)) { names.sensor_of_fans(id) } else { names.sensor(id) };
    sensors.into_iter().map(|s| choice(s.id.as_str(), name(&s.id), read(s))).collect()
}

/// Everything a cooler measures is there twice: by the id of that cooler, and by a plain one. With one cooler the plain ones are enough.
/// With several nobody could tell whose they are, except for the coolant, where it means each fan's own.
fn is_repeated(sensor: &SensorInfo, hardware: &SystemState) -> bool {
    let has = |id: String| hardware.sensors.iter().any(|s| s.id == id);
    match (hardware::only_controller(hardware), sensor.id.split_once('/'), sensor.id.strip_prefix(hardware::PLAIN)) {
        (Some(only), Some((device, part)), _) => device == only && has(format!("{}{part}", hardware::PLAIN)),
        (None, None, Some(part)) => {
            sensor.id != ids::COOLANT && hardware::controllers(hardware).iter().any(|c| has(format!("{}/{part}", c.id)))
        }
        _ => false,
    }
}

fn order(kind: SensorKind) -> u8 {
    match kind {
        SensorKind::Temperature => 0,
        SensorKind::Load => 1,
        SensorKind::Speed => 2,
        SensorKind::Power => 3,
        SensorKind::Clock => 4,
        SensorKind::Battery => 5,
        SensorKind::Voltage => 6,
        SensorKind::Current => 7,
        SensorKind::Switch => 8,
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use nocue_core::{
        ipc::ServiceEvent,
        state::{ChannelState, DeviceState},
    };

    use super::*;

    fn session(coolers: &[&str]) -> Session {
        let mut sensors = vec![
            SensorInfo::new(ids::CPU_LOAD, "CPU load", SensorKind::Load),
            SensorInfo::new(ids::CPU_TEMPERATURE, "CPU package", SensorKind::Temperature),
            SensorInfo::new(ids::COOLANT, "Coolant", SensorKind::Temperature),
            SensorInfo::new(ids::COOLER_PROBE, "Probe", SensorKind::Temperature),
        ];
        let mut state = SystemState::default();
        for (i, cooler) in coolers.iter().enumerate() {
            sensors.push(SensorInfo::new(hardware::coolant_id(cooler), "Coolant", SensorKind::Temperature));
            sensors.push(SensorInfo::new(format!("{cooler}/probe"), "Probe", SensorKind::Temperature));
            state.values.insert(hardware::coolant_id(cooler), 30.0 + i as f64);
            state.channels.push(ChannelState { device_id: (*cooler).into(), ..crate::demo::service::channel() });
            state.devices.push(DeviceState { id: (*cooler).into(), name: format!("Hub {}", i + 1), ..crate::demo::service::device() });
        }
        state.values.insert(ids::COOLANT.into(), 30.0);
        state.sensors = sensors;
        let mut session = Session::new(Duration::ZERO);
        session.on_event(ServiceEvent::State(Arc::new(state)), Duration::ZERO);
        session
    }

    fn names(session: &Session, in_use: &str, reader: Reader<'_>) -> Vec<String> {
        let all = list(session, |s| s.kind == SensorKind::Temperature, in_use, reader);
        all.into_iter().map(|c| format!("{} {}", c.name, c.detail)).collect()
    }

    #[test]
    fn with_one_cooler_nothing_is_there_twice() {
        let session = session(&["a:1"]);
        assert_eq!(names(&session, ids::COOLANT, Reader::Fans(None)), ["Coolant 30.0 °C", "CPU no reading", "Extra probe no reading"]);
        // Unless somebody uses it already.
        assert_eq!(names(&session, "a:1/probe", Reader::Other).last().map(String::as_str), Some("Hub 1: Probe no reading"));
        assert_eq!(names(&session, "gone", Reader::Other).last().map(String::as_str), Some("gone no reading"));
    }

    #[test]
    fn with_two_coolers_each_sensor_says_whose_it_is() {
        let session = session(&["a:1", "b:1"]);
        let all = ["Own coolant 30.0 °C", "Hub 1: Coolant 30.0 °C", "Hub 2: Coolant 31.0 °C", "CPU no reading"];
        assert_eq!(names(&session, "", Reader::Fans(None))[..4], all);
        assert_eq!(names(&session, "", Reader::Other)[0], "Coolant 30.0 °C", "a screen has none of its own");
        assert_eq!(names(&session, "", Reader::Other)[4..], ["Hub 1: Probe no reading", "Hub 2: Probe no reading"]);
        assert_eq!(names(&session, "", Reader::Fans(Some("b:1")))[0], "Own coolant 31.0 °C");
    }
}
