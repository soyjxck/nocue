// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{
    screen::WallClock,
    sensor::{SensorSnapshot, ids},
};

pub(super) struct Tile {
    pub name: String,
    pub value: Option<String>,
    pub percent: Option<u8>,
    // The history of a combined CPU/GPU tile is always temperature, never a mix with load.
    pub reading: Option<f64>,
}

fn load(value: Option<f64>) -> Option<u8> {
    value.filter(|v| (0.0..=100.0).contains(v)).map(|v| v.round() as u8)
}

fn temperature(c: f64, fahrenheit: bool, delta: bool) -> String {
    let (reading, unit) = if fahrenheit { (c * 1.8 + if delta { 0. } else { 32. }, 'F') } else { (c, 'C') };
    format!("{}°{unit}", reading.round() as i32)
}

fn processor(name: &str, temp: Option<String>, load: Option<u8>) -> (String, Option<String>) {
    match (temp, load) {
        (None, Some(percent)) => (format!("{name} LOAD"), Some(format!("{percent}%"))),
        (Some(temp), Some(percent)) => (format!("{name} {percent}%"), Some(temp)),
        (temp, None) => (name.into(), temp),
    }
}

pub(super) fn tile(kind: &str, sample: &SensorSnapshot, clock: WallClock, fahrenheit: bool) -> Tile {
    let celsius = |id: &str| sample.get(id).filter(|v| (-99.0..=200.0).contains(v));
    let reading = |id: &str, max| sample.get(id).filter(|v| (0.0..=max).contains(v));
    let power = |id| reading(id, 9999.);
    let rpm = |id: &str| reading(id, 65535.);
    let value = |label: &str, value, reading| Tile { name: label.into(), value, percent: None, reading };
    let number = |label, n: Option<f64>| value(label, n.map(|v| format!("{v:.0}")), n);
    let degrees = |label: &str, n: Option<f64>| value(label, n.map(|v| temperature(v, fahrenheit, kind == "coolant.delta")), n);
    let usage = |name: &str, reading| {
        let percent = load(reading);
        Tile { name: name.into(), value: percent.map(|v| format!("{v}%")), percent, reading: percent.and(reading) }
    };
    match kind {
        "cpu" | "gpu" => {
            let (name, temp, usage) =
                if kind == "cpu" { ("CPU", ids::CPU_TEMPERATURE, ids::CPU_LOAD) } else { ("GPU", ids::GPU_TEMPERATURE, ids::GPU_LOAD) };
            let percent = load(sample.get(usage));
            let reading = celsius(temp);
            let (name, value) = processor(name, reading.map(|v| temperature(v, fahrenheit, false)), percent);
            Tile { name, value, percent, reading }
        }
        "cpu.load" => usage("CPU LOAD", sample.get(ids::CPU_LOAD)),
        "gpu.load" => usage("GPU LOAD", sample.get(ids::GPU_LOAD)),
        "memory" => usage("RAM", sample.get(ids::MEMORY_LOAD)),
        "battery" => usage(
            "MIN BATT",
            sample
                .values
                .iter()
                .filter(|(id, _)| id.ends_with("/battery"))
                .map(|(_, v)| *v)
                .filter(|v| (0.0..=100.).contains(v))
                .reduce(f64::min),
        ),
        "time" => value(
            "TIME",
            (clock.hour < 24 && clock.minute < 60 && clock.second < 60)
                .then(|| format!("{:02}:{:02}:{:02}", clock.hour, clock.minute, clock.second)),
            None,
        ),
        "date" => value(
            "DATE",
            (clock.year > 0 && (1..=12).contains(&clock.month) && (1..=31).contains(&clock.day))
                .then(|| format!("{:02}/{:02}/{:02}", clock.day, clock.month, clock.year % 100)),
            None,
        ),
        "coolant" => degrees("COOLANT", celsius(ids::COOLANT)),
        "pump" => number("PUMP RPM", rpm(ids::PUMP_RPM)),
        "probe" => degrees("PROBE", celsius(ids::COOLER_PROBE)),
        "cpu.power" => number("CPU W", power(ids::CPU_POWER)),
        "cpu.clock" => number("CPU MHZ", reading(ids::CPU_CLOCK, 99999.)),
        "gpu.power" => number("GPU W", power(ids::GPU_POWER)),
        "gpu.clock" => number("GPU MHZ", reading(ids::GPU_CLOCK, 99999.)),
        "gpu.memory" => degrees("GPU VRAM", celsius(ids::GPU_MEMORY_TEMPERATURE)),
        "gpu.hotspot" => degrees("HOTSPOT", celsius(ids::GPU_HOTSPOT)),
        "gpu.fan" => number("GPU RPM", rpm(ids::GPU_FAN_RPM)),
        // Do not hide a failed sensor by substituting zero or reporting a partial total.
        "cpu.gpu.power" => number("CPU+GPU W", power(ids::CPU_POWER).zip(power(ids::GPU_POWER)).map(|(a, b)| a + b)),
        "hottest" => degrees("HOTTEST", celsius(ids::CPU_TEMPERATURE).zip(celsius(ids::GPU_TEMPERATURE)).map(|(a, b)| a.max(b))),
        "coolant.delta" => degrees("DELTA", celsius(ids::COOLANT).zip(celsius(ids::COOLER_PROBE)).map(|(a, b)| a - b)),
        _ => {
            if let Some(n) = kind.strip_prefix("fan").and_then(|s| s.parse().ok()) {
                number(&format!("F{n} RPM"), rpm(&ids::fan_rpm(n)))
            } else if let Some(n) = kind.strip_prefix("memory").and_then(|s| s.parse().ok()) {
                degrees(&format!("RAM {n}"), celsius(&ids::memory_temperature(n)))
            } else {
                value("", None, None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temperatures_and_processor_fallbacks() {
        assert_eq!(temperature(0., true, false), "32°F");
        assert_eq!(temperature(35.1, false, false), "35°C");
        assert_eq!(processor("CPU", None, Some(0)), ("CPU LOAD".into(), Some("0%".into())));
        assert_eq!(processor("GPU", None, None), ("GPU".into(), None));
        assert_eq!(processor("CPU", Some("51°C".into()), Some(98)), ("CPU 98%".into(), Some("51°C".into())));
    }

    #[test]
    fn derived_readings_need_two_valid_inputs_and_convert_differences_without_an_offset() {
        for (kind, first, second, expected) in [
            ("coolant.delta", ids::COOLANT, ids::COOLER_PROBE, "-18°F"),
            ("cpu.gpu.power", ids::CPU_POWER, ids::GPU_POWER, "70"),
            ("hottest", ids::CPU_TEMPERATURE, ids::GPU_TEMPERATURE, "104°F"),
        ] {
            let mut sample = SensorSnapshot::default();
            let read = |s: &SensorSnapshot| tile(kind, s, WallClock::default(), true).value;
            sample.values.insert(first.into(), 30.);
            assert_eq!(read(&sample), None);
            sample.values.insert(second.into(), f64::NAN);
            assert_eq!(read(&sample), None);
            sample.values.insert(second.into(), 40.);
            assert_eq!(read(&sample).as_deref(), Some(expected));
        }
    }
}
