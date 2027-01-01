// SPDX-License-Identifier: GPL-3.0-or-later
// Corsair fields and encodings from OpenLinkHub src/devices/{sabrev2proWU,sabrev2proW}/*.go, writeDPI, toggleDPI,
// buildPollingPacket, buildTogglePacket, buildSleepPacket, buildLiftHeightPacket, buttonByKey, buildKeyAssignmentPacket.
// Nikola Jurkovic, GPL-3.0-or-later. Native mouse action codes also documented in azaek/hrtz docs/PROTOCOL.md.
// The Compx wire layout is documented at https://github.com/AtsoIkonen/corsair-debounce-tool/blob/main/src/protocol.rs (MIT).
//! Individual kept settings only. Never change the left button or overwrite unknown actions.
use nocue_core::option::{Choice, DeviceOption, OptionKind, OptionValue};

use super::check_byte;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Rate,
    Stage,
    Dpi(u8),
    Button(u8),
    Debounce,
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
pub(super) const BUTTONS: &[(u8, &str, &str)] =
    &[(2, "right", "Right button"), (4, "middle", "Wheel button"), (8, "back", "Back button"), (16, "forward", "Forward button")];

impl Field {
    pub fn address(self) -> Option<(u8, u8)> {
        let id = match self {
            Self::Rate => 0,
            Self::Stage => 4,
            Self::Height => 10,
            Self::Dpi(index @ 0..=4) => return Some((12 + 4 * index, 4)),
            Self::Dpi(_) => return None,
            Self::Button(2) => return Some((0x64, 4)),
            Self::Button(4) => return Some((0x68, 4)),
            Self::Button(8) => return Some((0x6C, 4)),
            Self::Button(16) => return Some((0x70, 4)),
            Self::Button(_) => return None,
            Self::Debounce => 0xA9,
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
            Self::Button(bit) => {
                let &(_, id, name) = BUTTONS.iter().find(|b| b.0 == bit)?;
                (format!("button.{id}"), "Onboard buttons", name.into())
            }
            Self::Debounce => ("button.debounce".into(), "Onboard buttons", "Button debounce".into()),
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
        let (kind, value) = if matches!(self, Self::Button(_)) {
            let &[1, action, 0] = bytes else { return None };
            let &(_, action, _) = BUTTONS.iter().find(|b| b.0 == action)?;
            let choices = BUTTONS.iter().map(|&(_, id, name)| Choice { id: id.into(), name: name.into() }).collect();
            (OptionKind::Choice(choices), OptionValue::Choice(action.into()))
        } else if self == Self::Debounce {
            let &[ms @ 0..=20] = bytes else { return None };
            (OptionKind::Number { min: 0, max: 20, step: 1, unit: "ms".into() }, OptionValue::Number(ms.into()))
        } else if matches!(self, Self::Dpi(_)) {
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
            (Self::Button(2 | 4 | 8 | 16), OptionValue::Choice(id)) => vec![1, BUTTONS.iter().find(|b| b.1 == id)?.0, 0],
            (Self::Debounce, OptionValue::Number(ms @ 0..=20)) => vec![*ms as u8],
            (_, OptionValue::Choice(id)) => vec![self.codes()?.iter().find(|code| code.1 == id)?.0],
            (Self::Sync | Self::Angle | Self::Ripple, OptionValue::Switch(on)) => vec![u8::from(*on)],
            _ => return None,
        };
        bytes.push(check_byte(&bytes));
        Some(bytes)
    }
}
