// SPDX-License-Identifier: GPL-3.0-or-later
//! NEXUS status page. Fixed positions, even when a sensor goes missing, so the numbers never jump between tiles.
use super::layout::{EDGES, Page};
use nocue_core::{
    screen::WallClock,
    sensor::{SensorSnapshot, ids},
};

pub(super) const WIDTH: usize = 640;
pub(super) const HEIGHT: usize = 48;

type Color = [u8; 4];
const BACKGROUND: Color = [9, 15, 26, 255];
const RULE: Color = [40, 55, 76, 255];
const INK: Color = [245, 248, 255, 255];
const MISSING: Color = [128, 145, 164, 255];

fn load(value: Option<f64>) -> Option<u8> {
    value.filter(|v| (0.0..=100.0).contains(v)).map(|v| v.round() as u8)
}

fn temperature(value: Option<f64>, fahrenheit: bool) -> Option<String> {
    let c = value.filter(|v| (-99.0..=200.0).contains(v))?;
    let (reading, unit) = if fahrenheit { (c * 1.8 + 32., 'F') } else { (c, 'C') };
    Some(format!("{}°{unit}", reading.round() as i32))
}

fn processor(name: &str, temp: Option<String>, load: Option<u8>) -> (String, Option<String>) {
    match (temp, load) {
        (None, Some(percent)) => (format!("{name} LOAD"), Some(format!("{percent}%"))),
        (Some(temp), Some(percent)) => (format!("{name} {percent}%"), Some(temp)),
        (temp, None) => (name.into(), temp),
    }
}

struct Tile {
    name: String,
    value: Option<String>,
    percent: Option<u8>,
}

fn tile(kind: &str, sample: &SensorSnapshot, clock: WallClock, fahrenheit: bool) -> Tile {
    let temp = |id| temperature(sample.get(id), fahrenheit);
    let reading = |id, max| sample.get(id).filter(|v| (0.0..=max).contains(v)).map(|v| format!("{v:.0}"));
    let rpm = |id| reading(id, 65535.);
    let value = |label: &str, value| Tile { name: label.into(), value, percent: None };
    match kind {
        "cpu" | "gpu" => {
            let (name, temperature, usage) =
                if kind == "cpu" { ("CPU", ids::CPU_TEMPERATURE, ids::CPU_LOAD) } else { ("GPU", ids::GPU_TEMPERATURE, ids::GPU_LOAD) };
            let percent = load(sample.get(usage));
            let (name, value) = processor(name, temp(temperature), percent);
            Tile { name, value, percent }
        }
        "memory" | "battery" => {
            let (label, reading) = if kind == "memory" {
                ("RAM", sample.get(ids::MEMORY_LOAD))
            } else {
                // The lowest connected battery, never a synthetic zero if all are missing.
                (
                    "MIN BATT",
                    sample
                        .values
                        .iter()
                        .filter(|(id, _)| id.ends_with("/battery"))
                        .map(|(_, v)| *v)
                        .filter(|v| (0.0..=100.).contains(v))
                        .reduce(f64::min),
                )
            };
            let percent = load(reading);
            Tile { name: label.into(), value: percent.map(|v| format!("{v}%")), percent }
        }
        "time" => value(
            "TIME",
            (clock.hour < 24 && clock.minute < 60 && clock.second < 60)
                .then(|| format!("{:02}:{:02}:{:02}", clock.hour, clock.minute, clock.second)),
        ),
        "date" => value(
            "DATE",
            (clock.year > 0 && (1..=12).contains(&clock.month) && (1..=31).contains(&clock.day))
                .then(|| format!("{:02}/{:02}/{:02}", clock.day, clock.month, clock.year % 100)),
        ),
        "coolant" => value("COOLANT", temp(ids::COOLANT)),
        "pump" => value("PUMP RPM", rpm(ids::PUMP_RPM)),
        "probe" => value("PROBE", temp(ids::COOLER_PROBE)),
        "cpu.power" => value("CPU W", reading(ids::CPU_POWER, 9999.)),
        "cpu.clock" => value("CPU MHZ", reading(ids::CPU_CLOCK, 99999.)),
        "gpu.power" => value("GPU W", reading(ids::GPU_POWER, 9999.)),
        "gpu.clock" => value("GPU MHZ", reading(ids::GPU_CLOCK, 99999.)),
        "gpu.memory" => value("GPU VRAM", temp(ids::GPU_MEMORY_TEMPERATURE)),
        "gpu.hotspot" => value("HOTSPOT", temp(ids::GPU_HOTSPOT)),
        "gpu.fan" => value("GPU RPM", rpm(ids::GPU_FAN_RPM)),
        _ => {
            let n = kind.strip_prefix("fan").and_then(|s| s.parse().ok()).unwrap_or_default();
            value(&format!("F{n} RPM"), rpm(&ids::fan_rpm(n)))
        }
    }
}

pub(super) fn draw(sample: &SensorSnapshot, clock: WallClock, fahrenheit: bool, page: &Page) -> Vec<u8> {
    let accents =
        [[75, 226, 206, 255], [191, 160, 255, 255], [101, 191, 255, 255], [91, 221, 187, 255], [255, 192, 102, 255], [172, 193, 222, 255]];
    let mut frame = Canvas(BACKGROUND.repeat(WIDTH * HEIGHT));
    let mut left = 0;
    for (index, (kind, right)) in page.tiles().into_iter().zip(EDGES).enumerate() {
        let width = right - left;
        let accent = accents[index];
        if left != 0 {
            frame.rect(left, 6, 1, 36, RULE);
        }
        if kind.starts_with(|c: char| c.is_ascii_uppercase()) {
            let color = if page.touch { accent } else { MISSING };
            frame.rect(left + 5, 4, width - 10, 40, [21, 33, 51, 255]);
            frame.rect(left + 5, 4, width - 10, 2, color);
            frame.text(left, width, 12, kind, 2, color);
            frame.text(left, width, 32, &format!("TILE {}", index + 1), 1, INK);
        } else if kind != "blank" {
            let Tile { name, value, percent } = tile(kind, sample, clock, fahrenheit);
            frame.text(left, width, 4, &name, 2, accent);
            frame.text(left, width, 22, value.as_deref().unwrap_or("--"), 3, if value.is_some() { INK } else { MISSING });
            if let Some(p) = percent {
                let track = width - 16;
                frame.rect(left + 8, HEIGHT - 2, track, 2, RULE);
                frame.rect(left + 8, HEIGHT - 2, track * usize::from(p) / 100, 2, accent);
            }
        }
        left = right;
    }
    frame.0
}

struct Canvas(Vec<u8>);

impl Canvas {
    fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: Color) {
        for row in y..y + h {
            let start = (row * WIDTH + x) * 4;
            self.0[start..start + w * 4].as_chunks_mut::<4>().0.fill(color);
        }
    }

    fn text(&mut self, left: usize, width: usize, y: usize, text: &str, scale: usize, color: Color) {
        let columns = (text.chars().count() * 6).saturating_sub(1);
        if columns == 0 || columns > width {
            return;
        }
        let dx = scale.min(width / columns);
        let mut x = left + (width - columns * dx) / 2;
        for ch in text.chars() {
            for (row, bits) in glyph(ch).into_iter().enumerate() {
                for col in 0..5 {
                    if bits & (16 >> col) != 0 {
                        self.rect(x + col * dx, y + row * scale, dx, scale, color);
                    }
                }
            }
            x += 6 * dx;
        }
    }
}

// Original 5 x 7 lettering. Each row is five pixels, high bit on the left.
fn glyph(ch: char) -> [u8; 7] {
    match ch {
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [30, 1, 1, 14, 1, 1, 30],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 16, 30, 1, 1, 30],
        '6' => [14, 16, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 1, 14],
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'J' => [7, 2, 2, 2, 2, 18, 12],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 27, 17],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        '+' => [0, 4, 4, 31, 4, 4, 0],
        '/' => [1, 2, 2, 4, 8, 8, 16],
        'C' => [15, 16, 16, 16, 16, 16, 15],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [15, 16, 16, 23, 17, 17, 15],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 25, 25, 21, 19, 19, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        '°' => [14, 10, 14, 0, 0, 0, 0],
        '%' => [25, 26, 2, 4, 8, 11, 19],
        ':' => [0, 4, 4, 0, 4, 4, 0],
        '-' => [0, 0, 0, 14, 0, 0, 0],
        _ => [0; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_values_are_distinct_from_real_zeroes() {
        assert_eq!(temperature(Some(0.), true).as_deref(), Some("32°F"));
        assert_eq!(temperature(Some(35.1), false).as_deref(), Some("35°C"));
        assert_eq!(processor("CPU", None, Some(0)), ("CPU LOAD".into(), Some("0%".into())));
        assert_eq!(processor("GPU", None, None), ("GPU".into(), None));
        assert_eq!(processor("CPU", Some("51°C".into()), Some(98)), ("CPU 98%".into(), Some("51°C".into())));
        let mut sample = SensorSnapshot::default();
        let render = |sample: &SensorSnapshot| draw(sample, WallClock::default(), false, &Page::default());
        let blank = render(&sample);
        for id in [ids::GPU_LOAD, ids::CPU_TEMPERATURE, ids::COOLANT, ids::PUMP_RPM, ids::MEMORY_LOAD] {
            for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e99] {
                sample.values.insert(id.into(), bad);
                assert!(render(&sample) == blank);
            }
            sample.values.insert(id.into(), 0.);
            assert!(render(&sample) != blank);
            sample.values.clear();
        }
    }
}
