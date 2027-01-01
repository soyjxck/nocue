// SPDX-License-Identifier: GPL-3.0-or-later
use std::{collections::BTreeMap, time::Duration};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SensorKind {
    Temperature,
    Load,
    Speed,
    Power,
    Clock,
    Voltage,
    Current,
    /// In percent.
    Battery,
    /// 1 if it is so and 0 if not. The name says what, for example "Charging" or "Microphone muted".
    Switch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SensorInfo {
    pub id: String,
    pub name: String,
    pub kind: SensorKind,
}

impl SensorInfo {
    pub fn new(id: impl Into<String>, name: impl Into<String>, kind: SensorKind) -> Self {
        Self { id: id.into(), name: name.into(), kind }
    }
}

/// Well-known sensor ids. Curves, lighting and the screen refer to sensors only by id.
///
/// Those of the cooler mean the one that a curve belongs to, or the first one that has such a thing. Every sensor of a device can also be had
/// by the device's id, for example "commander-core:SERIAL/coolant".
pub mod ids {
    pub const COOLANT: &str = "cooler.coolant";
    pub const COOLER_PROBE: &str = "cooler.probe";
    pub const PUMP_RPM: &str = "cooler.pump.rpm";
    pub const CPU_TEMPERATURE: &str = "cpu.temperature";
    pub const CPU_GPU_TEMPERATURE: &str = "cpu-gpu.temperature";
    pub const CPU_LOAD: &str = "cpu.load";
    pub const CPU_CLOCK: &str = "cpu.clock";
    pub const CPU_POWER: &str = "cpu.power";
    pub const GPU_TEMPERATURE: &str = "gpu.temperature";
    pub const GPU_LOAD: &str = "gpu.load";
    pub const GPU_POWER: &str = "gpu.power";
    pub const GPU_HOTSPOT: &str = "gpu.hotspot";
    pub const GPU_MEMORY_TEMPERATURE: &str = "gpu.memory.temperature";
    pub const GPU_FAN_RPM: &str = "gpu.fan.rpm";
    pub const GPU_CLOCK: &str = "gpu.clock";
    pub const MEMORY_LOAD: &str = "memory.load";

    /// Memory thermometers in bus address order, starting at one.
    pub fn memory_temperature(index: usize) -> String {
        format!("memory.{index}.temperature")
    }

    /// Tachometer of a fan channel, for example "cooler.fan3.rpm".
    pub fn fan_rpm(channel: u8) -> String {
        format!("cooler.fan{channel}.rpm")
    }
}

/// Sensor id to value. A sensor that failed or does not exist is simply absent: never 0, never a stale number.
pub type Values = BTreeMap<String, f64>;

/// Include CPU and GPU cores, excluding memory and hot spots. The cooling controller
/// must see a missing reading when one component drops out of a mixed source.
pub fn add_chip_max(sensors: &mut Vec<SensorInfo>, values: &mut Values) {
    use ids::{CPU_GPU_TEMPERATURE, CPU_TEMPERATURE, GPU_TEMPERATURE};
    let gpu = |id: &str| {
        id == GPU_TEMPERATURE
            || id
                .strip_prefix("gpu.")
                .and_then(|id| id.strip_suffix(".temperature"))
                .is_some_and(|index| !index.is_empty() && index.bytes().all(|c| c.is_ascii_digit()))
    };
    let mut cpu = false;
    let mut graphics = false;
    let mut hottest = Some(0.0_f64);
    for sensor in sensors.iter().filter(|s| s.kind == SensorKind::Temperature) {
        if sensor.id == CPU_TEMPERATURE {
            cpu = true;
        } else if gpu(&sensor.id) {
            graphics = true;
        } else {
            continue;
        }
        let value = values.get(&sensor.id).copied().filter(|v| v.is_finite() && *v > 0.0);
        hottest = hottest.zip(value).map(|(a, b)| a.max(b));
    }
    sensors.retain(|s| s.id != CPU_GPU_TEMPERATURE);
    values.remove(CPU_GPU_TEMPERATURE);
    if cpu && graphics {
        sensors.push(SensorInfo::new(CPU_GPU_TEMPERATURE, "Hotter of CPU and GPU", SensorKind::Temperature));
        if let Some(value) = hottest {
            values.insert(CPU_GPU_TEMPERATURE.into(), value);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SensorSnapshot {
    /// When the values were read, counted from the start of the program. It never jumps, unlike the clock on the wall.
    pub at: Duration,
    pub values: Values,
}

impl SensorSnapshot {
    pub fn get(&self, id: &str) -> Option<f64> {
        self.values.get(id).copied()
    }
}

pub trait SensorSource: Send {
    /// What can be read right now. May change when a driver starts or stops.
    fn sensors(&self) -> Vec<SensorInfo>;

    /// Adds current values and leaves out what cannot be read.
    fn read_into(&mut self, values: &mut Values);
}
