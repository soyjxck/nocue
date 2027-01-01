// SPDX-License-Identifier: GPL-3.0-or-later
//! Power delivered to the PC and the PSU's input estimates are different readings.

use nocue_core::{
    sensor::SensorKind,
    state::{DeviceKind, DeviceState, SystemState},
};
use nocue_window::{PowerSummary, RailReading};

use crate::logic::{hardware, units};

const RAILS: [(&str, &str); 3] = [("12v", "+12 V"), ("5v", "+5 V"), ("3v3", "+3.3 V")];

fn value(state: &SystemState, id: &str, key: &str) -> Option<f64> {
    state.values.get(&format!("{id}/{key}")).copied().filter(|n| n.is_finite() && *n >= 0.0)
}

/// LINK reports one combined estimate only when every rail has a matching voltage and current.
/// Keep the hub as the owner of those readings, including when its other devices are renamed.
pub struct Linked<'a> {
    key: &'a str,
    pub name: &'a str,
    pub output: String,
}

pub fn linked<'a>(state: &'a SystemState, device: &DeviceState) -> Option<Linked<'a>> {
    if !device.connected || device.kind != DeviceKind::Cooler {
        return None;
    }
    hardware::sensors_of(state, &device.id).find_map(|(part, info)| {
        let key = part.strip_suffix("-estimated-output")?;
        if !key.starts_with("link-") || info.kind != SensorKind::Power {
            return None;
        }
        let name = info.name.strip_suffix(" estimated output").unwrap_or("LINK power supply");
        let output = units::reading("", value(state, &device.id, part)?, SensorKind::Power, false);
        Some(Linked { key, name, output })
    })
}

impl Linked<'_> {
    pub fn includes(&self, part: &str) -> bool {
        part.strip_prefix(self.key).is_some_and(|rest| rest == "-estimated-output" || rest.starts_with("-rail-"))
    }

    fn panel(self, state: &SystemState, id: &str) -> (PowerSummary, Vec<RailReading>) {
        let summary = PowerSummary { linked: self.name.into(), output: self.output.into(), ..Default::default() };
        let rails = RAILS.into_iter().zip([3, 2, 1]).map(|((_, name), index)| {
            let read = |what: &str, kind| {
                let key = format!("{}-rail-{index}-{what}", self.key);
                value(state, id, &key).map_or_else(|| "—".to_owned(), |n| units::reading("", n, kind, false)).into()
            };
            RailReading {
                name: name.into(),
                voltage: read("voltage", SensorKind::Voltage),
                current: read("current", SensorKind::Current),
                ..Default::default()
            }
        });
        (summary, rails.collect())
    }
}

pub fn output(state: &SystemState, device: &DeviceState) -> Option<String> {
    if !device.connected || device.kind != DeviceKind::PowerSupply {
        return None;
    }
    Some(units::reading("", value(state, &device.id, "power.out")?, SensorKind::Power, false))
}

/// Keep new or vendor-specific measurements in the normal readings grid.
pub fn in_panel(part: &str) -> bool {
    matches!(
        part,
        "power.out" | "power.rated" | "load" | "power.in.estimated" | "efficiency.estimated" | "fan.manual" | "fan.duty" | "ocp.multi"
    ) || part
        .split_once('.')
        .is_some_and(|(rail, quantity)| RAILS.iter().any(|(key, _)| rail == *key) && matches!(quantity, "voltage" | "current" | "power"))
}

fn controls(state: &SystemState, id: &str) -> String {
    let fan = match value(state, id, "fan.manual") {
        Some(0.0) => Some("Automatic fan".to_owned()),
        Some(1.0) => Some(match value(state, id, "fan.duty").filter(|v| *v <= 100.0) {
            Some(duty) => format!("Manual fan · {duty:.0}% requested"),
            None => "Manual fan · request unknown".to_owned(),
        }),
        _ => None,
    };
    let protection = match value(state, id, "ocp.multi") {
        Some(0.0) => Some("Single-rail +12 V protection"),
        Some(1.0) => Some("Multi-rail +12 V protection"),
        _ => None,
    };
    let mut parts: Vec<_> = [fan.as_deref(), protection].into_iter().flatten().collect();
    if state.devices.iter().any(|d| d.id == id && d.connected && d.options.iter().any(|o| o.id == "psu.fanAction")) {
        parts.push("Fan actions available below");
    } else if !parts.is_empty() {
        parts.push("Read only");
    }
    parts.join("  ·  ")
}

pub fn panel(state: &SystemState, device: &DeviceState) -> (PowerSummary, Vec<RailReading>) {
    use SensorKind::{Current, Load, Power, Voltage};
    if let Some(link) = linked(state, device) {
        return link.panel(state, &device.id);
    }
    if !device.connected || device.kind != DeviceKind::PowerSupply {
        return Default::default();
    }
    let read = |key: &str, kind| value(state, &device.id, key).map(|n| units::reading("", n, kind, false));
    let output = output(state, device);
    let load = output.as_ref().and_then(|_| value(state, &device.id, "load"));
    let estimates = [
        read("power.in.estimated", Power).map(|n| format!("{n} at the wall")),
        read("efficiency.estimated", Load).map(|n| format!("{n} efficiency")),
    ];
    let summary = PowerSummary {
        controls: controls(state, &device.id).into(),
        output: output.unwrap_or_default().into(),
        rating: read("power.rated", Power).unwrap_or_default().into(),
        load: load.map(|n| units::reading("", n, Load, false)).unwrap_or_default().into(),
        fraction: (load.unwrap_or_default() / 100.0).min(1.0) as f32,
        estimates: estimates.into_iter().flatten().collect::<Vec<_>>().join("  ·  ").into(),
        linked: Default::default(),
    };
    let rails = RAILS.into_iter().filter_map(|(key, name)| {
        let voltage = read(&format!("{key}.voltage"), Voltage);
        let current = read(&format!("{key}.current"), Current);
        let power = read(&format!("{key}.power"), Power);
        if voltage.is_none() && current.is_none() && power.is_none() {
            return None;
        }
        let cell = |reading: Option<String>| reading.unwrap_or_else(|| "—".into()).into();
        Some(RailReading { name: name.into(), voltage: cell(voltage), current: cell(current), power: cell(power) })
    });
    (summary, rails.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::service;

    #[test]
    fn fixed_requests_need_an_explicit_manual_mode_on_the_same_supply() {
        let mut state = SystemState::default();
        state.values.insert("psu/fan.duty".into(), 40.0);
        state.values.insert("other/fan.manual".into(), 1.0);
        assert!(controls(&state, "psu").is_empty());
        state.values.insert("psu/fan.manual".into(), 0.0);
        assert_eq!(controls(&state, "psu"), "Automatic fan  ·  Read only");
        state.values.insert("psu/fan.manual".into(), 1.0);
        state.values.insert("psu/ocp.multi".into(), 1.0);
        assert_eq!(controls(&state, "psu"), "Manual fan · 40% requested  ·  Multi-rail +12 V protection  ·  Read only");
        state.values.insert("psu/fan.duty".into(), 255.0);
        state.values.insert("psu/ocp.multi".into(), 0.0);
        assert!(controls(&state, "psu").contains("request unknown  ·  Single-rail"));
    }

    #[test]
    fn link_estimates_stay_with_their_hub_and_keep_the_rail_order() {
        use nocue_core::sensor::SensorInfo;
        let hub = DeviceState { id: "hub".into(), ..service::device() };
        let mut state = SystemState::default();
        let key = "link-ab12cd34ab12cd34";
        let id = format!("hub/{key}-estimated-output");
        state.sensors.push(SensorInfo::new(id.clone(), "HX1200i estimated output", SensorKind::Power));
        state.values.insert(id.clone(), 131.6);
        for (index, volts, amps) in [(1, 3.3, 2.0), (2, 5.0, 1.0), (3, 12.0, 10.0)] {
            state.values.insert(format!("hub/{key}-rail-{index}-voltage"), volts);
            state.values.insert(format!("hub/{key}-rail-{index}-current"), amps);
        }
        let (summary, rails) = panel(&state, &hub);
        assert_eq!((summary.linked.as_str(), summary.output.as_str()), ("HX1200i", "132 W"));
        assert_eq!((rails[0].name.as_str(), rails[0].voltage.as_str(), rails[0].current.as_str()), ("+12 V", "12.00 V", "10.0 A"));
        assert_eq!(rails[2].voltage, "3.30 V");
        assert_eq!(output(&state, &hub), None);
        state.values.remove(&id);
        assert_eq!(panel(&state, &hub), Default::default());
    }

    #[test]
    fn no_substitution_between_supplies_or_between_input_and_output() {
        let mut psu = DeviceState { id: "psu".into(), kind: DeviceKind::PowerSupply, ..service::device() };
        let mut state = SystemState::default();
        state.values.insert("other/power.out".into(), 400.0);
        state.values.insert("psu/power.in.estimated".into(), 450.0);
        state.values.insert("psu/5v.current".into(), 0.0);
        let (summary, rails) = panel(&state, &psu);
        assert!(summary.output.is_empty() && summary.load.is_empty());
        assert_eq!(summary.estimates, "450 W at the wall");
        assert_eq!(rails.len(), 1);
        assert_eq!((rails[0].current.as_str(), rails[0].voltage.as_str()), ("0.0 A", "—"));
        state.values.insert("psu/power.out".into(), 1050.0);
        state.values.insert("psu/load".into(), 105.0);
        let summary = panel(&state, &psu).0;
        assert_eq!((summary.load.as_str(), summary.fraction), ("105%", 1.0));
        psu.connected = false;
        assert_eq!(panel(&state, &psu), Default::default());
        assert_eq!(output(&state, &psu), None);
    }
}
