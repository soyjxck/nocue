// SPDX-License-Identifier: GPL-3.0-or-later
// IDs and LINEAR11 from Linux drivers/hwmon/corsair-psu.c, Wilken Gottwalt, GPL-2.0-or-later.
// Model curves and _input_power_at from liquidctl driver/corsair_hid_psu.py, Jonas Malaco and contributors, GPL-3.0-or-later.
use nocue_core::{device::Measured, sensor::SensorKind};

pub(super) struct Model {
    pub pid: u16,
    pub name: &'static str,
    pub watts: f64,
    // Input watts as a function of output watts at 115 V and 230 V respectively.
    curve: Option<[[f64; 3]; 2]>,
}

pub(super) const MODELS: &[Model] = &[
    Model { pid: 0x1c03, name: "HX550i", watts: 550.0, curve: None },
    Model { pid: 0x1c04, name: "HX650i", watts: 650.0, curve: None },
    Model {
        pid: 0x1c05,
        name: "HX750i",
        watts: 750.0,
        curve: Some([
            [0.00013153276902318052, 1.0118732314945875, 9.783796618886313],
            [9.268856467314546e-05, 1.0183515407387007, 8.279822175342481],
        ]),
    },
    Model {
        pid: 0x1c06,
        name: "HX850i",
        watts: 850.0,
        curve: Some([
            [0.00011552923724840388, 1.0111311876704099, 12.015296651918918],
            [8.126644224872423e-05, 1.0176256272095185, 10.29064044237385],
        ]),
    },
    Model {
        pid: 0x1c07,
        name: "HX1000i",
        watts: 1000.0,
        curve: Some([
            [9.48609754417109e-05, 1.017050986526972, 11.619826520447452],
            [9.649987544008507e-05, 1.0018241767296636, 12.759957859756842],
        ]),
    },
    Model {
        pid: 0x1c08,
        name: "HX1200i",
        watts: 1200.0,
        curve: Some([
            [6.244705156199815e-05, 1.0234738310580973, 15.293509559389241],
            [5.9413179794350966e-05, 1.0023670927127724, 15.886126793547152],
        ]),
    },
    Model { pid: 0x1c09, name: "RM550i", watts: 550.0, curve: None },
    Model {
        pid: 0x1c0a,
        name: "RM650i",
        watts: 650.0,
        curve: Some([
            [0.00017323493381072683, 1.004704472168603, 12.376592422281606],
            [0.0001241313631031037, 1.0284317478987164, 9.465259079360674],
        ]),
    },
    Model {
        pid: 0x1c0b,
        name: "RM750i",
        watts: 750.0,
        curve: Some([
            [0.00015013694263596336, 1.0047044721686027, 14.28068356417111],
            [0.00010460621468919797, 1.0173089573727216, 11.495900706372142],
        ]),
    },
    Model {
        pid: 0x1c0c,
        name: "RM850i",
        watts: 850.0,
        curve: Some([
            [0.00012280002467981107, 1.0159421430340847, 13.555472968718759],
            [8.816054254801031e-05, 1.0234738318592156, 10.832902491655597],
        ]),
    },
    Model {
        pid: 0x1c0d,
        name: "RM1000i",
        watts: 1000.0,
        curve: Some([
            [0.00010018433053123574, 1.0272313660072225, 14.092187353321624],
            [8.600634771656125e-05, 1.0289245073649413, 13.701515390258626],
        ]),
    },
    Model {
        pid: 0x1c1e,
        name: "HX1000i (2022)",
        watts: 1000.0,
        curve: Some([
            [0.00012038623467957958, 0.9899868099948035, 13.125601514017152],
            [8.725695209710315e-05, 1.0017598021499974, 9.789546063300154],
        ]),
    },
    Model {
        pid: 0x1c1f,
        name: "HX1500i",
        watts: 1500.0,
        curve: Some([
            [6.605968230747892e-05, 1.0125991461405333, 17.96728350708451],
            [4.634428233657273e-05, 1.0183515407387007, 16.559644350684962],
        ]),
    },
    Model {
        pid: 0x1c23,
        name: "HX1200i ATX 3.1",
        watts: 1200.0,
        curve: Some([
            [9.930197967499293e-05, 1.003634953854399, 13.956713659543981],
            [4.716701557627399e-05, 1.031689131040792, 8.562560345390088],
        ]),
    },
    Model {
        pid: 0x1c27,
        name: "HX1200i ATX 3.1 #2",
        watts: 1200.0,
        curve: Some([
            [8.701178559061476e-05, 1.0119502460041445, 12.725770701505295],
            [3.4692421780176756e-05, 1.0391630676290817, 7.429785098514605],
        ]),
    },
];

/// SMBus LINEAR11 has two independent signed fields. Sign extend before scaling.
pub(super) fn linear11(bytes: [u8; 2]) -> f64 {
    let word = i16::from_le_bytes(bytes);
    let exponent = word >> 11;
    let mantissa = (word << 5) >> 5;
    f64::from(mantissa) * 2.0_f64.powi(i32::from(exponent))
}

pub(super) fn reading(id: &str, name: &str, kind: SensorKind, value: f64) -> Measured {
    Measured { id: id.into(), name: name.into(), kind, value }
}

/// A case fan can follow the warmer PSU sensor. If either is missing, a curve must
/// see a missing input, not a plausible drop in temperature from the surviving one.
pub(super) fn add_max_temperature(readings: &mut Vec<Measured>) {
    let temperature = |id| readings.iter().find(|m| m.id == id && m.kind == SensorKind::Temperature).map(|m| m.value);
    if let (Some(vrm), Some(case)) = (temperature("temperature.vrm"), temperature("temperature.case")) {
        readings.push(reading("temperature.max", "Hotter of VRM and case", SensorKind::Temperature, vrm.max(case)));
    }
}

/// Only a measured total qualifies. Rails are sampled at different times, and
/// the AX1600i's diagnostic power.native can disagree with the delivered power.
pub(super) fn add_load(readings: &mut Vec<Measured>, rated: f64) {
    if let Some(output) = readings.iter().find(|m| m.id == "power.out" && m.kind == SensorKind::Power).map(|m| m.value) {
        readings.push(reading("power.rated", "Rated power", SensorKind::Power, rated));
        // Short peaks above the rating are still readings.
        readings.push(reading("load", "Output load", SensorKind::Load, 100.0 * output / rated));
    }
}

impl Model {
    /// These are estimates from efficiency curves, never AC volts times amps (apparent power).
    /// liquidctl documents poor accuracy below 10% load. Don't extrapolate to overload either.
    pub fn estimates(&self, mains: Option<f64>, output: Option<f64>, readings: &mut Vec<Measured>) {
        let (Some([low, high]), Some(v), Some(w)) = (self.curve, mains, output) else { return };
        if !(self.watts * 0.1..=self.watts).contains(&w) || !(90.0..=264.0).contains(&v) {
            return;
        }
        let at = |[a, b, c]: [f64; 3]| a * w * w + b * w + c;
        let input = at(low) + (at(high) - at(low)) * (v - 115.0) / 115.0;
        if input > w {
            readings.push(reading("power.in.estimated", "Estimated input power", SensorKind::Power, input.round()));
            // Load is the core's percentage unit for non-battery readings.
            readings.push(reading("efficiency.estimated", "Estimated efficiency", SensorKind::Load, (100.0 * w / input).round()));
        }
    }
}
