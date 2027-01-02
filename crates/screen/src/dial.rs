// SPDX-License-Identifier: GPL-3.0-or-later
//! How sensors are shown: short names, short numbers, and what a full arc means.
use nocue_core::sensor::{SensorInfo, SensorKind, ids};

/// One reading, ready to draw. Equal dials look the same.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dial {
    pub label: String,
    /// `None` when the sensor is missing: drawn as a dash, never as 0.
    pub value: Option<String>,
    pub unit: &'static str,
    /// How much of the arc is filled, out of `STEPS`.
    pub fill: u16,
    /// How far a temperature is from normal, 0, to too hot, `HEAT_STEPS`.
    pub heat: u16,
}

/// Half a degree on the largest arc, about two pixels: smaller moves are not worth a new picture.
pub const STEPS: u16 = 540;
/// The colour changes about as little from one to the next as can be seen.
pub const HEAT_STEPS: u16 = 48;

/// How one sensor is shown. Temperatures are in Celsius.
#[derive(Clone, Debug)]
pub struct Scale {
    pub label: String,
    kind: SensorKind,
    /// What an empty and a full arc mean.
    range: (f64, f64),
    /// Where a temperature starts to look warm, and where it is too hot.
    heat: (f64, f64),
}

impl Scale {
    pub fn of(id: &str, known: &[SensorInfo]) -> Self {
        use SensorKind::{Clock, Load, Power, Speed, Temperature};
        // Those of one device are called "device/coolant". Whatever is before the slash may be a serial number and is nobody's business.
        let (device, own) = id.rsplit_once('/').map_or(("", id), |(device, own)| (device, own));
        match id {
            _ if !device.is_empty() && own == "coolant" => Self::of(ids::COOLANT, known),
            _ if !device.is_empty() && own == "probe" => Self::of(ids::COOLER_PROBE, known),
            // Mains input can reach 300 V. The usual voltage scale is for the output rails.
            _ if own == "voltage.in" => Self::plain("Input voltage", SensorKind::Voltage).between(None, Some(300.0)),
            ids::COOLANT => Self::new("Coolant", Temperature, (20.0, 60.0), (40.0, 52.0)),
            ids::COOLER_PROBE => Self::new("Probe", Temperature, (20.0, 60.0), (40.0, 52.0)),
            ids::CPU_TEMPERATURE => Self::new("CPU", Temperature, (20.0, 100.0), (72.0, 95.0)),
            ids::GPU_TEMPERATURE => Self::new("GPU", Temperature, (20.0, 100.0), (70.0, 88.0)),
            // Both are far warmer than the rest of a card, and may be.
            ids::GPU_HOTSPOT => Self::new("GPU hot spot", Temperature, (20.0, 110.0), (85.0, 105.0)),
            ids::GPU_MEMORY_TEMPERATURE => Self::new("GPU memory", Temperature, (20.0, 110.0), (85.0, 105.0)),
            ids::CPU_LOAD => Self::plain("CPU load", Load),
            ids::GPU_LOAD => Self::plain("GPU load", Load),
            ids::MEMORY_LOAD => Self::plain("Memory", Load),
            ids::CPU_POWER => Self::plain("CPU power", Power).between(None, Some(300.0)),
            ids::GPU_POWER => Self::plain("GPU power", Power),
            ids::CPU_CLOCK => Self::plain("CPU clock", Clock),
            ids::GPU_CLOCK => Self::plain("GPU clock", Clock).between(None, Some(3000.0)),
            ids::PUMP_RPM => Self::plain("Pump", Speed),
            ids::GPU_FAN_RPM => Self::plain("GPU fan", Speed),
            _ => match known.iter().find(|s| s.id == id) {
                Some(info) => Self::plain(info.name.trim_end_matches(" temperature"), info.kind),
                None => Self::unknown(own),
            },
        }
    }

    /// With other ends, if the user has chosen any.
    pub fn between(self, low: Option<f64>, high: Option<f64>) -> Self {
        let range = (low.unwrap_or(self.range.0), high.unwrap_or(self.range.1));
        Self { range: if range.0 < range.1 { range } else { self.range }, ..self }
    }

    /// How far up the scale a reading is, from 0 to 1.
    pub fn part(&self, value: f64) -> f64 {
        ((value - self.range.0) / (self.range.1 - self.range.0)).clamp(0.0, 1.0)
    }

    fn new(label: &str, kind: SensorKind, range: (f64, f64), heat: (f64, f64)) -> Self {
        Self { label: label.into(), kind, range, heat }
    }

    fn plain(label: &str, kind: SensorKind) -> Self {
        let range = match kind {
            SensorKind::Temperature => (20.0, 100.0),
            SensorKind::Load => (0.0, 100.0),
            SensorKind::Speed => (0.0, 3000.0),
            SensorKind::Power => (0.0, 600.0),
            SensorKind::Clock => (0.0, 6000.0),
            SensorKind::Voltage => (0.0, 14.0),
            SensorKind::Current => (0.0, 60.0),
            SensorKind::Battery => (0.0, 100.0),
            SensorKind::Switch => (0.0, 1.0),
        };
        Self::new(label, kind, range, (60.0, 85.0))
    }

    /// A sensor that has gone, so that nothing describes it but its id.
    fn unknown(id: &str) -> Self {
        let kind = match id.rsplit('.').next() {
            Some("load") => SensorKind::Load,
            Some("rpm") => SensorKind::Speed,
            Some("power") => SensorKind::Power,
            Some("clock") => SensorKind::Clock,
            _ => SensorKind::Temperature,
        };
        match id.strip_prefix("cooler.fan").and_then(|rest| rest.strip_suffix(".rpm")) {
            Some(number) => Self::plain(&format!("Fan {number}"), kind),
            None => Self::plain(id, kind),
        }
    }

    pub fn read(&self, reading: Option<f64>, fahrenheit: bool) -> Dial {
        let label = self.label.clone();
        let Some(value) = reading else { return Dial { label, value: None, unit: "", fill: 0, heat: 0 } };
        let (text, unit) = match self.kind {
            SensorKind::Temperature => (whole(if fahrenheit { value * 1.8 + 32.0 } else { value }), "°"),
            SensorKind::Load | SensorKind::Battery => (whole(value), "%"),
            SensorKind::Power => (whole(value), "W"),
            // The last digit is only noise.
            SensorKind::Speed => (whole((value / 10.0).round() * 10.0), "RPM"),
            SensorKind::Clock => (format!("{:.1}", value.clamp(0.0, 99_000.0) / 1000.0), "GHz"),
            // Every hundredth counts at 1.25 V, and none at 12 V.
            SensorKind::Voltage => (if value.abs() < 9.995 { tenths(value, 2) } else { tenths(value, 1) }, "V"),
            SensorKind::Current => (tenths(value, 1), "A"),
            // Figures are as high as capitals, so words among them are written in capitals.
            SensorKind::Switch => (if value >= 0.5 { "YES" } else { "NO" }.into(), ""),
        };
        let heat = if self.kind == SensorKind::Temperature { steps(value, self.heat, HEAT_STEPS) } else { 0 };
        Dial { label, value: Some(text), unit, fill: steps(value, self.range, STEPS), heat }
    }
}

fn steps(value: f64, (low, high): (f64, f64), count: u16) -> u16 {
    (((value - low) / (high - low)).clamp(0.0, 1.0) * f64::from(count)).round() as u16
}

fn tenths(value: f64, places: usize) -> String {
    format!("{:.places$}", value.clamp(-999.0, 999.0)).replace('-', "−")
}

/// With a real minus sign. Limited to five digits, so that nonsense from a driver stays short.
fn whole(value: f64) -> String {
    (value.clamp(-99_999.0, 99_999.0).round() as i32).to_string().replace('-', "−")
}
