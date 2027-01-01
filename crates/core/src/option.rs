// SPDX-License-Identifier: GPL-3.0-or-later
//! What the user can set on a device beyond cooling, lighting and screens: which fans hang on which port, the sensitivity of a mouse, the
//! sidetone of a headset. The driver says what there is, and the app shows it without knowing the device.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::color::Rgb;

/// The values that the user has chosen, by the id of the option. One that a device does not know, or that does not fit, is left out.
pub type Options = BTreeMap<String, OptionValue>;

/// The optional PSU curve uses whole degrees Celsius and duty percentages.
/// Both the settings dialog and the device driver validate this same representation.
pub fn psu_curve(text: &str) -> Option<Vec<(u8, u8)>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    if text.len() > 80 || text.trim() != text {
        return None;
    }
    let number = |part: &str| {
        let digits = part.trim_matches(' ');
        if digits.len() > 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u8>().ok()
    };
    let mut points = Vec::with_capacity(8);
    for pair in text.split(',') {
        let (t, duty) = pair.split_once(':')?;
        let (t, duty) = (number(t)?, number(duty)?);
        if points.len() >= 8
            || !(1..=125).contains(&t)
            || !(30..=100).contains(&duty)
            || points.last().is_some_and(|&(temp, percent)| t <= temp || duty < percent)
        {
            return None;
        }
        points.push((t, duty));
    }
    (points.len() >= 2 && points.last()?.1 == 100).then_some(points)
}

/// Interpolate validated PSU curve points for the live driver and the simulated supply.
pub fn psu_curve_duty(points: &[(u8, u8)], temperature: f64) -> Option<u8> {
    if !(1.0..=150.0).contains(&temperature) {
        return None;
    }
    let mut points = points.iter().copied();
    let mut left = points.next()?;
    if temperature <= f64::from(left.0) {
        return Some(left.1);
    }
    for right in points {
        if temperature <= f64::from(right.0) {
            // The shared validator guarantees increasing temperatures and
            // nondecreasing duty. Round up only after interpolation.
            let above = temperature - f64::from(left.0);
            let rise = f64::from(right.1) - f64::from(left.1);
            let span = f64::from(right.0) - f64::from(left.0);
            return Some((f64::from(left.1) + above * rise / span).ceil() as u8);
        }
        left = right;
    }
    Some(left.1)
}

#[test]
fn psu_curves_use_increasing_temperatures_and_end_at_full_speed() {
    assert_eq!(psu_curve(""), Some(vec![]));
    assert_eq!(psu_curve("001 : 030, 45:30,125:100"), Some(vec![(1, 30), (45, 30), (125, 100)]));
    for bad in [
        "1:100",
        "0:40,50:100",
        "1:30,126:100",
        "20:29,45:100",
        "1:30,2:101",
        "2:30,2:100",
        "30:80,40:70,50:100",
        "1:30,2:99",
        "+1:30,3:100",
        "10:30,20:100 ",
        "1:30,2:100,",
        "1:30,\t2:100",
        "0010:30,25:100",
        "1:30,2:40,3:50,4:60,5:70,6:80,7:90,8:95,9:100",
    ] {
        assert!(psu_curve(bad).is_none(), "{bad}");
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OptionValue {
    Switch(bool),
    /// The id of one of the choices, or a short label for a text option.
    Choice(String),
    Number(i32),
    Color(Rgb),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OptionKind {
    Switch,
    Choice(Vec<Choice>),
    /// A display label rendered with the device's printable ASCII font.
    Text {
        max: usize,
    },
    #[serde(rename_all = "camelCase")]
    Number {
        min: i32,
        max: i32,
        step: i32,
        /// For example "DPI". Empty for a plain number.
        unit: String,
    },
    Color,
}

impl OptionKind {
    /// Whether a device that has this option can take this value.
    pub fn fits(&self, value: &OptionValue) -> bool {
        match (self, value) {
            (Self::Switch, OptionValue::Switch(_)) | (Self::Color, OptionValue::Color(_)) => true,
            (Self::Choice(choices), OptionValue::Choice(id)) => choices.iter().any(|choice| choice.id == *id),
            (Self::Text { max }, OptionValue::Choice(text)) => text.len() <= *max && text.bytes().all(|b| (32..=126).contains(&b)),
            (Self::Number { min, max, step, .. }, OptionValue::Number(number)) => {
                (min..=max).contains(&number) && number.checked_sub(*min).is_some_and(|above| above % (*step).max(1) == 0)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceOption {
    /// Stable within the device, for example "port1.fans".
    pub id: String,
    /// Plain English, as the user reads it.
    pub name: String,
    /// What it belongs to, for example "RGB port 1". Options with the same one stand together.
    pub group: String,
    pub kind: OptionKind,
    /// How it is now.
    pub value: OptionValue,
    /// How it is as long as the user has set nothing.
    pub usual: OptionValue,
    /// The device keeps it, also without noCUE and in another PC. Its memory wears out, so it is written once for each change that the user
    /// makes, and only if it is different.
    pub is_kept: bool,
    /// It decides what the device consists of, such as how many LEDs it has. So a change takes effect when the device is opened again, which
    /// noCUE does at once.
    pub reopens: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn label_length_and_font_are_checked_before_writing() {
        let kind = OptionKind::Text { max: 4 };
        for text in ["", " PC!"] {
            assert!(kind.fits(&OptionValue::Choice(text.into())));
        }
        for text in ["12345", "ß", "a\n", "\u{7f}"] {
            assert!(!kind.fits(&OptionValue::Choice(text.into())));
        }
        assert!(!kind.fits(&OptionValue::Number(0)));
    }
}
