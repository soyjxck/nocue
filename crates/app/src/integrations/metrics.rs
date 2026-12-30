// SPDX-License-Identifier: GPL-3.0-or-later
//! Prometheus text format. Labels contain only fixed tokens and numeric
//! positions in this snapshot. Device names, paths, serials, and free text
//! never enter the response, even escaped. Slots can change after hotplug.
use nocue_core::{
    device::ChannelKind,
    sensor::{SensorKind, ids},
    state::{AlertLevel, CoolingStatus, SystemState},
};
use std::fmt::Write;

const CHANNELS: usize = 128;
const SENSORS: usize = 512;

// Keep useful public sensor names without exposing the device prefix.
// Unknown sensors still have a unit and their own numbered slot.
fn label(id: &str) -> &str {
    match id.rsplit_once('/').map_or(id, |(_, part)| part) {
        key @ (ids::CPU_TEMPERATURE
        | ids::CPU_CLOCK
        | ids::CPU_POWER
        | ids::CPU_LOAD
        | ids::GPU_TEMPERATURE
        | ids::GPU_CLOCK
        | ids::GPU_POWER
        | ids::GPU_LOAD
        | ids::GPU_HOTSPOT
        | ids::GPU_MEMORY_TEMPERATURE
        | ids::GPU_FAN_RPM
        | ids::MEMORY_LOAD
        | ids::COOLANT
        | ids::COOLER_PROBE
        | ids::PUMP_RPM
        | "coolant"
        | "probe"
        | "pump.rpm"
        | "fan.rpm"
        | "voltage.in"
        | "current.in"
        | "power.in"
        | "power.out"
        | "power.native"
        | "power.rated"
        | "temperature.case"
        | "temperature.vrm"
        | "battery"
        | "charging"
        | "load") => key,
        _ => "other",
    }
}

pub(super) fn render(state: &SystemState) -> String {
    use CoolingStatus::*;
    use SensorKind::*;
    let mut out = String::new();
    out.push_str("# TYPE nocue_cooling_status gauge\n");
    for (status, name) in
        [(Disconnected, "disconnected"), (Normal, "normal"), (Failsafe, "failsafe"), (Critical, "critical"), (Blocked, "blocked")]
    {
        let _ = writeln!(out, "nocue_cooling_status{{state=\"{name}\"}} {}", u8::from(state.cooling == status));
    }
    out.push_str("# TYPE nocue_alerts gauge\n");
    for (level, name) in [(AlertLevel::Info, "info"), (AlertLevel::Warning, "warning"), (AlertLevel::Critical, "critical")] {
        let count = state.alerts.iter().filter(|a| a.level == level).count();
        let _ = writeln!(out, "nocue_alerts{{level=\"{name}\"}} {count}");
    }
    let connected = state.devices.iter().filter(|d| d.connected).count();
    let _ = writeln!(out, "# TYPE nocue_connected_devices gauge\nnocue_connected_devices {connected}");

    // Zero means a host-wide reading or no device in the snapshot.
    let device = |id: &str| state.devices.iter().take(128).position(|d| d.id == id).map_or(0, |n| n + 1);
    for metric in ["channel_rpm", "channel_duty_ratio", "channel_target_ratio"] {
        let _ = writeln!(out, "# TYPE nocue_{metric} gauge");
        for (slot, channel) in state.channels.iter().take(CHANNELS).enumerate() {
            let ratio = |n: u8| f64::from(n) / 100.0;
            let value = match metric {
                "channel_rpm" => channel.rpm.map(f64::from),
                "channel_duty_ratio" => channel.duty.map(ratio),
                _ => channel.target.map(ratio),
            };
            let Some(value) = value else { continue };
            let kind = match channel.kind {
                ChannelKind::Fan => "fan",
                ChannelKind::Pump => "pump",
            };
            let owner = device(&channel.device_id);
            let _ = writeln!(
                out,
                "nocue_{metric}{{device=\"{owner}\",kind=\"{kind}\",slot=\"{}\",channel=\"{}\"}} {value:?}",
                slot + 1,
                channel.index
            );
        }
    }

    // Keep each family together. The source uses MHz and percentages.
    for (kind, metric) in [
        (Temperature, "temperature_celsius"),
        (Load, "load_ratio"),
        (Speed, "speed_rpm"),
        (Power, "power_watts"),
        (Clock, "clock_hertz"),
        (Voltage, "voltage_volts"),
        (Current, "current_amperes"),
        (Battery, "battery_ratio"),
        (Switch, "switch"),
    ] {
        let _ = writeln!(out, "# TYPE nocue_{metric} gauge");
        for (slot, sensor) in state.sensors.iter().take(SENSORS).enumerate() {
            if sensor.kind != kind || sensor.id.len() > 256 {
                continue;
            }
            let Some(&raw) = state.values.get(&sensor.id) else { continue };
            let value = match kind {
                Load | Battery => raw / 100.0,
                Clock => raw * 1_000_000.0,
                _ => raw,
            };
            if !value.is_finite() {
                continue;
            }
            let owner = sensor.id.split_once('/').map_or(0, |(id, _)| device(id));
            let name = label(&sensor.id);
            let _ = writeln!(out, "nocue_{metric}{{device=\"{owner}\",sensor=\"{name}\",slot=\"{}\"}} {value:?}", slot + 1);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocue_core::{
        sensor::SensorInfo,
        state::{Alert, ChannelState},
    };

    #[test]
    fn exports_live_values_without_free_text_or_device_identifiers() {
        let private = "serial-PRIVATE\"\\C:\\folder\ninjected 1";
        let mut state = SystemState {
            cooling: CoolingStatus::Critical,
            alerts: vec![Alert::new(private, AlertLevel::Warning, private)],
            channels: vec![ChannelState {
                device_id: private.into(),
                key: private.into(),
                index: 3,
                name: private.into(),
                kind: ChannelKind::Pump,
                rpm: Some(0),
                duty: None,
                target: Some(75),
                follows: Some(private.into()),
            }],
            ..Default::default()
        };
        for (id, kind, value) in [
            (format!("{private}/coolant"), SensorKind::Temperature, 42.5),
            (ids::CPU_CLOCK.into(), SensorKind::Clock, 2500.0),
            (private.into(), SensorKind::Battery, 61.0),
        ] {
            state.sensors.push(SensorInfo::new(&id, private, kind));
            state.values.insert(id, value);
        }
        let text = render(&state);
        assert!(!text.contains("PRIVATE") && !text.contains("folder") && !text.contains("injected"));
        assert!(text.contains("nocue_cooling_status{state=\"critical\"} 1\n"));
        assert!(text.contains("nocue_alerts{level=\"warning\"} 1\n"));
        assert!(text.contains("sensor=\"coolant\",slot=\"1\"} 42.5\n"));
        assert!(text.contains("sensor=\"cpu.clock\",slot=\"2\"} 2500000000.0\n"));
        assert!(text.contains("sensor=\"other\",slot=\"3\"} 0.61\n"));
        assert!(text.contains("channel=\"3\"} 0.0\n"));
        assert!(text.contains("channel=\"3\"} 0.75\n"));
        assert!(!text.contains("\nnocue_channel_duty_ratio{"));
    }

    #[test]
    fn caps_series_and_omits_missing_and_nonfinite_readings() {
        let mut state = SystemState::default();
        for i in 0..SENSORS + 10 {
            let key = format!("custom{i}");
            state.sensors.push(SensorInfo::new(&key, "private", SensorKind::Clock));
            let value = match i {
                0 => continue,
                1 => f64::NAN,
                2 => f64::NEG_INFINITY,
                3 => f64::MAX,
                _ => 25.0,
            };
            state.values.insert(key, value);
        }
        let text = render(&state);
        assert!(text.ends_with('\n'));
        // The fixed severity label "info" is valid. Only inspect sample values for infinities.
        assert!(!text.contains("custom"));
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            assert!(line.split_whitespace().last().and_then(|s| s.parse::<f64>().ok()).is_some_and(f64::is_finite));
        }
        let samples: std::collections::BTreeSet<_> = text.lines().filter(|l| l.starts_with("nocue_clock_hertz{")).collect();
        assert_eq!(samples.len(), SENSORS - 4);
    }
}
