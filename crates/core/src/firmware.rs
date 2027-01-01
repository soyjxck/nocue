// SPDX-License-Identifier: GPL-3.0-or-later
//! A browser handoff for directly attached devices. No firmware or URLs cross the pipe.
use serde::{Deserialize, Serialize};

use crate::state::DeviceKind;

/// Directly wired Bragi devices from Corsair's browser compatibility list.
/// The driver separately checks the USB collections, serial and mode before a handoff.
fn supported(pid: u16) -> Option<(DeviceKind, &'static str)> {
    use DeviceKind::{Keyboard, Mouse};
    Some(match pid {
        0x1BAC => (Mouse, "KATAR PRO XT"),
        0x1B7A => (Mouse, "SABRE PRO CS"),
        0x1B79 => (Mouse, "SABRE RGB PRO"),
        0x1B9E => (Mouse, "M65 RGB ULTRA"),
        0x2B03 => (Mouse, "M55"),
        0x1B7C | 0x1B7D | 0x1BC5 => (Keyboard, "K100 RGB"),
        0x1BFE | 0x2B05 => (Keyboard, "K55 CORE RGB"),
        0x1BAF | 0x1BC3 | 0x1BCF => (Keyboard, "K65 RGB MINI"),
        0x1BFD | 0x1BFF | 0x2B0A => (Keyboard, "K70 CORE RGB"),
        0x2B01 => (Keyboard, "K70 CORE TKL"),
        0x1BC0 => (Keyboard, "K70 MAX"),
        0x2B14 => (Keyboard, "K70 PRO TKL"),
        // 1BC6 also has an NXP path outside the Bragi driver's reservation.
        0x1BB3 | 0x1BC4 | 0x1BD4 => (Keyboard, "K70 RGB PRO"),
        0x1BB9 => (Keyboard, "K70 RGB TKL CHAMPION SERIES"),
        0x2B0D => (Keyboard, "VANGUARD 96"),
        0x2B0E => (Keyboard, "VANGUARD 96 PRO"),
        _ => return None,
    })
}

pub fn model(pid: u16) -> Option<&'static str> {
    supported(pid).map(|(_, name)| name)
}

pub fn kind(pid: u16) -> Option<DeviceKind> {
    supported(pid).map(|(kind, _)| kind)
}

/// Verified LVFS snapshot, 2026-12-30. A historical comparison, never an install decision.
pub fn record(pid: u16) -> Option<(&'static str, &'static str)> {
    match pid {
        0x1BAC => Some(("1.6.26", "2022-05-26")),
        0x1B7A => Some(("1.15.25", "2022-05-26")),
        0x1B79 => Some(("1.15.30", "2022-08-25")),
        _ => None,
    }
}

/// Only the canonical format produced by these devices. The build number spans two bytes.
pub fn version(value: &str) -> Option<(u8, u8, u16)> {
    if value.len() > 13 {
        return None;
    }
    let mut fields = value.split('.');
    let (major, minor, build): (u8, u8, u16) = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
    (value == format!("{major}.{minor}.{build}") && (major, minor, build) != (0, 0, 0)).then_some((major, minor, build))
}

/// Device IDs can contain serial numbers. Keep them out of logs, URLs and diagnostics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FirmwareTarget {
    pub id: String,
    pub pid: u16,
    pub version: String,
}

impl FirmwareTarget {
    /// Structural validation only. The driver must still verify the attached physical device.
    pub fn valid(&self) -> bool {
        let prefix = match kind(self.pid) {
            Some(DeviceKind::Mouse) => "mouse:",
            Some(DeviceKind::Keyboard) => "keyboard:",
            _ => return false,
        };
        let Some(serial) = self.id.strip_prefix(prefix) else { return false };
        (2..=64).contains(&serial.len())
            && serial.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'/' | b'\\' | b'@'))
            && serial.bytes().skip(1).any(|b| Some(b) != serial.bytes().next())
            && !serial.eq_ignore_ascii_case(&format!("{:04X}", self.pid))
            && version(&self.version).is_some()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FirmwareState {
    pub targets: Vec<FirmwareTarget>,
    pub paused: Option<FirmwareTarget>,
    /// The reserved model has remained absent. The driver checks again before clearing.
    pub can_clear: bool,
    pub problem: Option<String>,
}

impl FirmwareState {
    pub fn is_empty(&self) -> bool {
        self.targets.is_empty() && self.paused.is_none() && !self.can_clear && self.problem.is_none()
    }
}

pub trait FirmwareStore: Send + Sync {
    fn load(&self) -> Result<Option<FirmwareTarget>, String>;
    fn save(&self, paused: &FirmwareTarget) -> Result<(), String>;
    /// Compare and clear under the same writer lock. Never erase a different reservation on resume.
    fn clear_if(&self, expected: &FirmwareTarget) -> Result<(), String>;
}

pub trait FirmwareControl: Send + Sync {
    /// A snapshot only. Never wait for USB or disk here.
    fn status(&self) -> FirmwareState;
    /// Acknowledge only after all access is closed and the reservation will survive restart.
    fn pause(&self, target: &FirmwareTarget) -> Result<(), String>;
    /// Return a freshly read runtime version. Keep the reservation on failure.
    fn resume(&self, target: &FirmwareTarget) -> Result<String, String>;
    /// The owner has retired the missing device and confirmed the updater has finished.
    fn clear(&self, _target: &FirmwareTarget) -> Result<(), String> {
        Err("This firmware pause cannot be cleared.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_three_reviewed_mice_have_version_records() {
        let mut count = 0;
        let mut wired = 0;
        for pid in 0..=u16::MAX {
            if model(pid).is_some() {
                wired += 1;
            }
            if let Some((value, _)) = record(pid) {
                assert_eq!(kind(pid), Some(DeviceKind::Mouse));
                assert!(version(value).is_some());
                count += 1;
            }
        }
        assert_eq!(count, 3);
        assert_eq!(wired, 25);
        for pid in [0x0C32, 0x0C33, 0x1B94, 0x1BA6, 0x1B93, 0x1BC6, 0x1B73, 0x1B98, 0x2B02] {
            assert!(model(pid).is_none());
        }
    }

    #[test]
    fn reject_noncanonical_versions_and_ambiguous_ids() {
        for bad in ["1.2", "+1.2.3", "1.2.003", "0.0.0", "1.2.3.4", "256.0.0", "1.1.65536", "1.1.1\n"] {
            assert!(version(bad).is_none());
        }
        assert!(version("1.10.0") > version("1.9.65535"));
        let mut target = FirmwareTarget { id: "mouse:A1B2".into(), pid: 0x1BAC, version: "1.6.26".into() };
        assert!(target.valid());
        let mut keyboard = FirmwareTarget { pid: 0x1BC0, ..target.clone() };
        assert!(!keyboard.valid());
        keyboard.id = "keyboard:A1B2".into();
        assert!(keyboard.valid());
        for bad in ["", "mouse:1BAC", "mouse:abc@here", "mouse:0000", "mouse:ab/c", "mouse:ab\\c", "mat:abc", "mouse:xx\n"] {
            target.id = bad.into();
            assert!(!target.valid());
        }
    }
}
