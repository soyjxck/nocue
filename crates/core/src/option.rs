// SPDX-License-Identifier: GPL-3.0-or-later
//! What the user can set on a device beyond cooling, lighting and screens: which fans hang on which port, the sensitivity of a mouse, the
//! sidetone of a headset. The driver says what there is, and the app shows it without knowing the device.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::color::Rgb;

/// The values that the user has chosen, by the id of the option. One that a device does not know, or that does not fit, is left out.
pub type Options = BTreeMap<String, OptionValue>;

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
