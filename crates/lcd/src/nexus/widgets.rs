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

// Match nocue_engine::public::sensor_key without depending on the engine. The
// public key lets a user copy a sensor from nocuectl without putting a device
// serial in a page code. If a key is missing or ambiguous, keep the tile empty.
fn source_id<'a>(sample: &'a SensorSnapshot, id: &'a str) -> Option<&'a str> {
    let Some(hex) = id.strip_prefix("sensor-") else { return Some(id) };
    if hex.len() != 16 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let key = u64::from_str_radix(hex, 16).ok()?;
    let mut matches = sample
        .values
        .keys()
        .filter(|name| name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |n, b| (n ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)) == key);
    let matched = matches.next()?;
    matches.next().is_none().then_some(matched.as_str())
}

pub(super) fn tile(kind: &str, sample: &SensorSnapshot, clock: WallClock, fahrenheit: bool) -> Tile {
    let get = |id: &str| source_id(sample, id).and_then(|key| sample.get(key));
    let celsius = |id: &str| get(id).filter(|v| (-99.0..=200.0).contains(v));
    let reading = |id: &str, max| get(id).filter(|v| (0.0..=max).contains(v));
    let power = |id| reading(id, 9999.);
    let rpm = |id: &str| reading(id, 65535.);
    // CORE XT and DUO expose the first fan as channel zero. Tile numbers are the printed port numbers.
    let fan = |port: u8| {
        let index = port.checked_sub(u8::from(sample.values.contains_key("cooler.fan0.rpm")))?;
        rpm(&ids::fan_rpm(index))
    };
    let value = |label: &str, value, reading| Tile { name: label.into(), value, percent: None, reading };
    let number = |label, n: Option<f64>| value(label, n.map(|v| format!("{v:.0}")), n);
    let degrees = |label: &str, n: Option<f64>| value(label, n.map(|v| temperature(v, fahrenheit, kind == "coolant.delta")), n);
    let usage = |name: &str, reading| {
        let percent = load(reading);
        Tile { name: name.into(), value: percent.map(|v| format!("{v}%")), percent, reading: percent.and(reading) }
    };
    // Device-qualified sources in a saved page have an explicit display unit.
    // Never guess the unit from a serial number or fall back to another device.
    if let Some((unit, id)) = kind.split_once('@') {
        return match unit {
            "temp" => degrees("TEMP", celsius(id)),
            "rpm" => number("RPM", rpm(id)),
            "percent" => usage("LEVEL", get(id)),
            "watts" => number("WATTS", power(id)),
            "volts" | "amps" => {
                let n = reading(id, 999.);
                value(if unit == "volts" { "VOLTS" } else { "AMPS" }, n.map(|v| format!("{v:.2}")), n)
            }
            _ => value("", None, None),
        };
    }
    match kind {
        "cpu.temp" => degrees("CPU", celsius(ids::CPU_TEMPERATURE)),
        "gpu.temp" => degrees("GPU", celsius(ids::GPU_TEMPERATURE)),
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
        "time12" => value(
            if clock.hour < 12 { "TIME AM" } else { "TIME PM" },
            (clock.hour < 24 && clock.minute < 60).then(|| {
                let hour = (clock.hour + 11) % 12 + 1;
                format!("{hour}:{:02}{}", clock.minute, if clock.hour < 12 { "A" } else { "P" })
            }),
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
        "fan.min" | "fan.max" => {
            let fans = (1..=12).filter_map(fan);
            if kind == "fan.min" { number("MIN RPM", fans.reduce(f64::min)) } else { number("MAX RPM", fans.reduce(f64::max)) }
        }
        // Do not hide a failed sensor by substituting zero or reporting a partial total.
        "cpu.gpu.power" => number("CPU+GPU W", power(ids::CPU_POWER).zip(power(ids::GPU_POWER)).map(|(a, b)| a + b)),
        "hottest" => degrees("HOTTEST", celsius(ids::CPU_TEMPERATURE).zip(celsius(ids::GPU_TEMPERATURE)).map(|(a, b)| a.max(b))),
        "coolant.delta" => degrees("DELTA", celsius(ids::COOLANT).zip(celsius(ids::COOLER_PROBE)).map(|(a, b)| a - b)),
        _ => {
            if let Some(n) = kind.strip_prefix("fan").and_then(|s| s.parse().ok()) {
                number(&format!("F{n} RPM"), fan(n))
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
    fn fan_tiles_and_extremes_follow_the_printed_ports() {
        for first in [0, 1] {
            let mut sample = SensorSnapshot::default();
            for offset in 0..6 {
                sample.values.insert(ids::fan_rpm(first + offset), 900. + 100. * f64::from(offset));
            }
            let read = |kind: &str, sample: &SensorSnapshot| tile(kind, sample, WallClock::default(), false).reading;
            assert_eq!(read("fan1", &sample), Some(900.));
            assert_eq!(read("fan6", &sample), Some(1400.));
            assert_eq!(read("fan.min", &sample), Some(900.));
            sample.values.insert(ids::fan_rpm(first), 1750.);
            assert_eq!(read("fan.max", &sample), Some(1750.));
            sample.values.remove(&ids::fan_rpm(first + 2));
            assert_eq!(read("fan3", &sample), None);
            assert_eq!(read("fan4", &sample), Some(1200.));
            // An explicit sensor id always names the original channel.
            assert_eq!(read("rpm@cooler.fan1.rpm", &sample), Some(if first == 0 { 1000. } else { 1750. }));
        }
    }

    #[test]
    fn named_sensor_units_min_max_and_twelve_hour_clock() {
        let mut sample = SensorSnapshot::default();
        sample.values.insert(ids::fan_rpm(1), 0.);
        sample.values.insert(ids::fan_rpm(2), 1250.);
        sample.values.insert(ids::fan_rpm(3), -1.);
        sample.values.insert(ids::fan_rpm(12), f64::NAN);
        sample.values.insert("dev/value".into(), 10.25);
        for (kind, expected) in [
            ("temp@dev/value", "50°F"),
            ("temp@sensor-96aba7627d6bb0b6", "50°F"),
            ("rpm@dev/value", "10"),
            ("volts@dev/value", "10.25"),
            ("amps@dev/value", "10.25"),
            ("watts@dev/value", "10"),
            ("percent@dev/value", "10%"),
            ("fan.min", "0"),
            ("fan.max", "1250"),
        ] {
            assert_eq!(tile(kind, &sample, WallClock::default(), true).value.as_deref(), Some(expected));
        }
        for key in ["temp@sensor-96aba7627d6bb0b7", "temp@sensor-bad", "percent@another/value"] {
            assert_eq!(tile(key, &sample, WallClock::default(), true).value, None);
        }
        for (hour, expected) in [(0, Some("12:00A")), (12, Some("12:00P")), (23, Some("11:00P")), (255, None)] {
            assert_eq!(tile("time12", &sample, WallClock { hour, ..Default::default() }, false).value.as_deref(), expected);
        }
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
