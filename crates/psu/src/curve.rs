// SPDX-License-Identifier: GPL-3.0-or-later
//! A saved curve describes a calculation. Permission to write is always
//! separate, belongs to the live HID connection and cannot be restored.
use nocue_core::{
    device::{DeviceError, DeviceResult, Measured},
    option::{DeviceOption, OptionKind, OptionValue, Options, psu_curve},
    sensor::SensorKind::Load,
};

use crate::data::reading;

pub(super) const CURVE: &str = "psu.fanCurve";

#[derive(Default, Clone)]
pub(super) struct Curve {
    text: String,
    points: Vec<(u8, u8)>,
}

impl Curve {
    pub fn saved(options: &Options) -> Self {
        options.get(CURVE).and_then(|v| Self::parse(v).ok()).unwrap_or_default()
    }

    fn parse(value: &OptionValue) -> DeviceResult<Self> {
        if let OptionValue::Choice(text) = value
            && let Some(points) = psu_curve(text)
        {
            return Ok(Self { text: text.clone(), points });
        }
        Err(DeviceError::not_allowed("Use 2 to 8 rising points ending at 100%, such as 30:40,45:65,60:100."))
    }

    pub fn replace(&mut self, value: &OptionValue) -> DeviceResult<()> {
        // A malformed imported setting must not leave the old curve available
        // under a different description in the settings UI.
        *self = Self::default();
        *self = Self::parse(value)?;
        Ok(())
    }

    pub fn option(&self, can_boost: bool) -> DeviceOption {
        DeviceOption {
            id: CURVE.into(),
            name: if can_boost { "Fan curve (°C:duty %)" } else { "Fan curve preview (°C:duty %)" }.into(),
            group: "Power supply fan".into(),
            kind: OptionKind::Text { max: 80 },
            value: OptionValue::Choice(self.text.clone()),
            usual: OptionValue::Choice(String::new()),
            is_kept: false,
            reopens: false,
        }
    }

    pub fn enabled(&self) -> bool {
        !self.points.is_empty()
    }

    pub fn duty(&self, temperature: f64) -> Option<u8> {
        nocue_core::option::psu_curve_duty(&self.points, temperature)
    }

    pub fn preview(&self, readings: &mut Vec<Measured>) -> Option<u8> {
        let duty = self.duty(readings.iter().find(|m| m.id == "temperature.max")?.value)?;
        readings.push(reading("fan.curveDuty", "Fan curve target", Load, f64::from(duty)));
        Some(duty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_plateaux_interpolation_and_temperature_bounds() {
        let curve = Curve::parse(&OptionValue::Choice("20:30, 30:30, 60:70, 70:100".into())).unwrap();
        for (input, duty) in [
            (1.0, 30),
            (20.0, 30),
            (25.0, 30),
            (30.0, 30),
            (30.25, 31),
            (32.5, 34),
            (45.0, 50),
            (60.0, 70),
            (68.0, 94),
            (70.0, 100),
            (125.0, 100),
            (150.0, 100),
        ] {
            assert_eq!(curve.duty(input), Some(duty));
        }
        for input in [f64::NAN, f64::NEG_INFINITY, 0.0, 150.25, f64::INFINITY] {
            assert_eq!(curve.duty(input), None);
        }
        assert_eq!(Curve::default().duty(40.0), None);
    }
}
