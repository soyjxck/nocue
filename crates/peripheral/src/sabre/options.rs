// SPDX-License-Identifier: GPL-3.0-or-later
// Corsair fields and encodings from OpenLinkHub src/devices/{sabrev2proWU,sabrev2proW}/*.go, writeDPI, toggleDPI,
// buildPollingPacket, buildTogglePacket, buildSleepPacket, buildLiftHeightPacket. Nikola Jurkovic, GPL-3.0-or-later.
// The Compx wire layout is documented at https://github.com/AtsoIkonen/corsair-debounce-tool/blob/main/src/protocol.rs (MIT).
//! Individual kept settings only. There is deliberately no general memory editor or key assignment command.
use nocue_core::option::{Choice, DeviceOption, OptionKind, OptionValue};

use super::check_byte;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Rate,
    Stage,
    Dpi(u8),
    Height,
    Sync,
    Angle,
    Ripple,
    Sleep,
}

const RATES: &[(u8, &str, &str)] = &[(1, "1000", "1000 Hz"), (16, "2000", "2000 Hz"), (32, "4000", "4000 Hz"), (64, "8000", "8000 Hz")];
const HEIGHTS: &[(u8, &str, &str)] = &[(0, "low", "Low"), (3, "medium", "Medium"), (4, "high", "High")];
const TIMERS: &[(u8, &str, &str)] = &[
    (6, "1", "After 1 minute"),
    (18, "3", "After 3 minutes"),
    (30, "5", "After 5 minutes"),
    (60, "10", "After 10 minutes"),
    (120, "20", "After 20 minutes"),
    (180, "30", "After 30 minutes"),
    (240, "40", "After 40 minutes"),
];
const STAGES: &[(u8, &str, &str)] = &[(0, "1", "1"), (1, "2", "2"), (2, "3", "3"), (3, "4", "4"), (4, "5", "5")];

impl Field {
    pub fn address(self) -> Option<(u8, u8)> {
        let id = match self {
            Self::Rate => 0,
            Self::Stage => 4,
            Self::Height => 10,
            Self::Dpi(index @ 0..=4) => return Some((12 + 4 * index, 4)),
            Self::Dpi(_) => return None,
            Self::Sync => 0xAB,
            Self::Sleep => 0xAD,
            Self::Angle => 0xAF,
            Self::Ripple => 0xB1,
        };
        Some((id, 2))
    }

    fn codes(self) -> Option<&'static [(u8, &'static str, &'static str)]> {
        match self {
            Self::Rate => Some(RATES),
            Self::Stage => Some(STAGES),
            Self::Height => Some(HEIGHTS),
            Self::Sleep => Some(TIMERS),
            _ => None,
        }
    }

    pub fn describe(self, data: &[u8]) -> Option<DeviceOption> {
        let (id, group, name) = match self {
            Self::Rate => ("polling.rate".into(), "Mouse", "Polling rate".into()),
            Self::Stage => ("dpi.step".into(), "Sensitivity", "Active stage".into()),
            Self::Dpi(index @ 0..=4) => (format!("dpi.{}", index + 1), "Sensitivity", format!("Stage {}", index + 1)),
            Self::Dpi(_) => return None,
            Self::Height => ("lift.height".into(), "Sensor", "Lift-off height".into()),
            Self::Sync => ("motion.sync".into(), "Sensor", "Motion sync".into()),
            Self::Angle => ("angle.snapping".into(), "Sensor", "Straighten lines (angle snapping)".into()),
            Self::Ripple => ("ripple.control".into(), "Sensor", "Ripple control".into()),
            Self::Sleep => ("sleep.time".into(), "Power", "Goes to sleep".into()),
        };
        let (&check, bytes) = data.split_last()?;
        if check_byte(bytes) != check {
            return None;
        }
        let (kind, value) = if matches!(self, Self::Dpi(_)) {
            // A mouse with distinct horizontal and vertical sensitivity must keep both.
            let &[x, y, high @ (0 | 0x44 | 0x88)] = bytes else { return None };
            if x != y {
                return None;
            }
            let steps = i32::from(x) + i32::from(high / 0x44) * 256;
            (OptionKind::Number { min: 100, max: 33000, step: 50, unit: "DPI".into() }, OptionValue::Number((steps + 1) * 50))
        } else {
            let &[v] = bytes else { return None };
            if let Some(codes) = self.codes() {
                let code = codes.iter().find(|code| code.0 == v)?;
                let choices = codes.iter().map(|&(_, id, name)| Choice { id: id.into(), name: name.into() }).collect();
                (OptionKind::Choice(choices), OptionValue::Choice(code.1.into()))
            } else if v <= 1 {
                (OptionKind::Switch, OptionValue::Switch(v == 1))
            } else {
                return None;
            }
        };
        kind.fits(&value).then(|| DeviceOption {
            id,
            name,
            group: group.into(),
            kind,
            usual: value.clone(),
            value,
            is_kept: true,
            reopens: false,
        })
    }

    pub fn encode(self, value: &OptionValue) -> Option<Vec<u8>> {
        let mut bytes = match (self, value) {
            (Self::Dpi(0..=4), OptionValue::Number(dpi)) if (100..=33000).contains(dpi) && dpi % 50 == 0 => {
                let [low, high] = u16::try_from(dpi / 50 - 1).ok()?.to_le_bytes();
                vec![low, low, high.checked_mul(0x44)?]
            }
            (_, OptionValue::Choice(id)) => vec![self.codes()?.iter().find(|code| code.1 == id)?.0],
            (Self::Sync | Self::Angle | Self::Ripple, OptionValue::Switch(on)) => vec![u8::from(*on)],
            _ => return None,
        };
        bytes.push(check_byte(&bytes));
        Some(bytes)
    }
}
