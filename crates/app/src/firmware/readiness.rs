// SPDX-License-Identifier: GPL-3.0-or-later
//! Use the service's live USB candidates. Display names can give guidance, never permission.
use nocue_core::{
    firmware::{FirmwareTarget, kind, model, version},
    state::{CoolingStatus, DeviceKind, DeviceState, SystemState},
};

pub(super) fn target<'a>(state: &'a SystemState, checked: Option<&Verification>, id: &str) -> Result<&'a FirmwareTarget, &'static str> {
    let t = candidate(state, id)?;
    if let Some(last) = checked.filter(|last| last.concerns(t))
        && (last.unexpected() || last.recheck(Some(state)) != Recheck::Matched)
    {
        return Err("Review the last firmware check in Devices before another update.");
    }
    Ok(t)
}

pub(super) fn candidates<'a>(state: &'a SystemState, checked: Option<&'a Verification>) -> impl Iterator<Item = &'a FirmwareTarget> {
    state.firmware.targets.iter().filter_map(move |t| target(state, checked, &t.id).ok())
}

fn candidate<'a>(state: &'a SystemState, id: &str) -> Result<&'a FirmwareTarget, &'static str> {
    let device = state.devices.iter().find(|d| d.id == id && d.connected).ok_or("")?;
    let Some(target) = state.firmware.targets.iter().find(|t| t.id == id) else {
        return Err(guidance(device).unwrap_or_default());
    };
    if !target.valid() {
        return Err("noCUE couldn’t verify the USB identity and version. Check the original device.");
    }
    if state.firmware.targets.iter().filter(|t| t.id == id || t.pid == target.pid).count() != 1 {
        return Err("More than one match. Before starting an update, connect only one device of this model.");
    }
    if device.parent.is_some() {
        return Err("Use a direct USB connection. noCUE can’t release a receiver and its paired devices together.");
    }
    if device.problem.is_some() || device.cooling.is_some() {
        return Err("Check the device connection and resolve any device problem first.");
    }
    if kind(target.pid) != Some(device.kind) || model(target.pid) != Some(device.name.as_str()) {
        return Err("The model doesn’t match the USB target. Check the original device.");
    }
    if device.firmware.as_ref() != Some(&target.version) {
        return Err("The firmware readings disagree. Wait for a fresh reading before starting a check.");
    }
    Ok(target)
}

/// The app doesn't get a PID for an unreserved device. These hints must never choose an updater or image.
fn guidance(device: &DeviceState) -> Option<&'static str> {
    let name = device.name.as_str();
    Some(match (device.kind, name) {
        (DeviceKind::Cooler, "iCUE LINK System Hub") => {
            "The hub and connected devices can have separate versions. Keep cooling active. noCUE can’t update the hub."
        }
        (DeviceKind::Cooler, _) if name.contains("ELITE LCD") || name == "Commander Core cooler" => {
            "The Commander CORE and ELITE LCD have separate firmware. Keep cooling active. Ask Corsair for help with the affected part."
        }
        (DeviceKind::Cooler, _) => "Keep cooling active. noCUE can’t confirm that cooling would continue during an update.",
        (DeviceKind::Screen, "Elite LCD screen" | "ELITE LCD pump cap") => {
            "The pump cap and Commander CORE have separate firmware. For an error icon, keep cooling active and contact Corsair."
        }
        (DeviceKind::Keyboard, "GALLEON 100 SD" | "CLIPPER PRO MINI 60") => {
            "Use Corsair Web Hub on a PC without noCUE or other device tools. noCUE can’t verify this keyboard after an update."
        }
        (DeviceKind::Mouse, "HARPOON V2 WIRELESS") => {
            "Corsair Web Hub checks the mouse by USB data cable. Use a PC without noCUE or other device tools."
        }
        (DeviceKind::Mouse, "SABRE V2 PRO CF" | "SABRE V2 PRO MG") => {
            "Use the original receiver in Corsair Web Hub on a PC without noCUE or other device tools. Look under Device Setting."
        }
        (DeviceKind::Mouse, "SABRE V2 PRO") | (DeviceKind::Keyboard, "VANGUARD 96 WIRELESS") => {
            "Check the exact model in Corsair Web Hub under Device Settings. Use a PC without noCUE or other device tools."
        }
        (DeviceKind::Mouse, "SABRE V3 PRO") | (DeviceKind::Accessory, "SABRE V3 PRO receiver") => {
            "For PureVector models, check the mouse and receiver separately in Corsair Web Hub. Use a PC without noCUE or other device tools."
        }
        (DeviceKind::Accessory, _) if name.ends_with(" receiver") => {
            "Receiver and device firmware are separate. noCUE can’t release the receiver and every paired device together."
        }
        (DeviceKind::Keyboard | DeviceKind::Mouse | DeviceKind::Headset, _) if device.parent.is_some() => {
            "This device uses a receiver. noCUE can’t release both for an update. Ask Corsair about this exact combination."
        }
        (DeviceKind::Keyboard | DeviceKind::Mouse, _) if device.firmware.as_deref().and_then(version).is_none() => {
            "No verified firmware version. A browser check needs a supported wired model with a readable version and a unique USB identity."
        }
        (DeviceKind::Keyboard | DeviceKind::Mouse, _) => {
            "No matching USB target. The browser updater needs a supported wired model connected directly with a unique identity."
        }
        _ if device.firmware.as_ref().is_some_and(|v| !v.is_empty()) => "Check Corsair’s support information for updates to this model.",
        _ => return None,
    })
}

/// Only the latest verified resume in this service connection. Keep the private ID in memory.
pub(super) struct Verification {
    pub before: FirmwareTarget,
    pub readback: String,
    pub expected: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Recheck<'a> {
    Waiting,
    DifferentDevice,
    DifferentVersion(&'a str),
    Matched,
}

impl Verification {
    pub fn concerns(&self, other: &FirmwareTarget) -> bool {
        other.pid == self.before.pid || other.id == self.before.id
    }

    pub fn unexpected(&self) -> bool {
        self.expected.as_ref().is_some_and(|expected| expected != &self.readback)
    }

    pub fn recheck<'a>(&self, state: Option<&'a SystemState>) -> Recheck<'a> {
        let Some(state) = state.filter(|s| s.cooling != CoolingStatus::Blocked && s.firmware.problem.is_none()) else {
            return Recheck::Waiting;
        };
        if state.firmware.targets.iter().any(|t| self.concerns(t) && (self.before.pid != t.pid || self.before.id != t.id)) {
            return Recheck::DifferentDevice;
        }
        match candidate(state, &self.before.id) {
            Ok(t) if t.version == self.readback => Recheck::Matched,
            Ok(t) => Recheck::DifferentVersion(&t.version),
            Err(_) => Recheck::Waiting,
        }
    }

    pub fn message(&self) -> String {
        let name = model(self.before.pid).unwrap_or("Device");
        let current = &self.readback;
        if let Some(expected) = &self.expected
            && expected != current
        {
            format!("{name} resumed with {current}. You entered {expected}. Check with Corsair before another update.")
        } else if *current == self.before.version {
            format!("{name} resumed. Firmware is still {current}.")
        } else {
            format!("{name} resumed. Firmware changed from {} to {current}.", self.before.version)
        }
    }

    pub fn note(&self, recheck: Recheck<'_>) -> String {
        let status = match recheck {
            Recheck::Waiting => "Waiting for the original device to report again.",
            Recheck::DifferentDevice => "The USB identity changed. Check the original device.",
            Recheck::DifferentVersion(now) => {
                return format!(
                    "{} The device now reports a different version ({now}). Contact Corsair before another update.",
                    self.message()
                );
            }
            Recheck::Matched if self.unexpected() => return self.message(),
            Recheck::Matched if self.expected.is_some() => "Your entry and both device readings agree.",
            Recheck::Matched => "The device reported the same version again.",
        };
        format!("{} {status}", self.message())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(kind: DeviceKind, name: &str) -> DeviceState {
        DeviceState {
            kind,
            name: name.into(),
            id: "mouse:EXAMPLE".into(),
            connected: true,
            parent: None,
            firmware: None,
            cooling: None,
            problem: None,
            is_tested: false,
            needs_consent: false,
            keys: vec![],
            options: vec![],
            zones: vec![],
        }
    }

    #[test]
    fn read_only_guides_need_no_version_and_can_never_authorize_a_handoff() {
        for (kind, name, detail) in [
            (DeviceKind::Mouse, "HARPOON V2 WIRELESS", "data cable"),
            (DeviceKind::Mouse, "SABRE V2 PRO CF", "receiver"),
            (DeviceKind::Mouse, "SABRE V2 PRO MG", "receiver"),
            (DeviceKind::Mouse, "SABRE V2 PRO", "Device Settings"),
            (DeviceKind::Keyboard, "VANGUARD 96 WIRELESS", "Web Hub"),
            (DeviceKind::Keyboard, "GALLEON 100 SD", "Web Hub"),
            (DeviceKind::Keyboard, "CLIPPER PRO MINI 60", "Web Hub"),
            (DeviceKind::Accessory, "SABRE V3 PRO receiver", "separately"),
            (DeviceKind::Cooler, "H150i ELITE LCD XT", "separate firmware"),
            (DeviceKind::Screen, "Elite LCD screen", "Commander CORE"),
            (DeviceKind::Mouse, "KATAR PRO XT", "No verified firmware"),
        ] {
            let state = SystemState { devices: vec![device(kind, name)], ..Default::default() };
            assert!(candidate(&state, "mouse:EXAMPLE").unwrap_err().contains(detail), "{name}");
        }
    }

    #[test]
    fn every_supported_usb_model_must_return_with_its_original_identity_and_version() {
        for pid in (0..=u16::MAX).filter(|pid| model(*pid).is_some()) {
            let mut d = device(kind(pid).unwrap(), model(pid).unwrap());
            if d.kind == DeviceKind::Keyboard {
                d.id = "keyboard:EXAMPLE".into();
            }
            d.firmware = Some("1.10.0".into());
            let before = FirmwareTarget { pid, id: d.id.clone(), version: "1.9.65535".into() };
            let checked = Verification { before, readback: "1.10.0".into(), expected: Some("1.10.0".into()) };
            let mut state = SystemState { devices: vec![d], ..Default::default() };
            assert!(checked.recheck(Some(&state)) == Recheck::Waiting);
            let target = FirmwareTarget { version: "1.10.0".into(), ..checked.before.clone() };
            state.firmware.targets.push(target.clone());
            assert!(checked.recheck(Some(&state)) == Recheck::Matched, "{pid:04X}");
            assert!(checked.note(Recheck::Matched).contains("agree"));
            state.firmware.targets.push(target);
            assert!(checked.recheck(Some(&state)) == Recheck::Waiting);
            state.firmware.targets.pop();
            state.firmware.targets[0].id.push('2');
            assert!(checked.recheck(Some(&state)) == Recheck::DifferentDevice);
            assert!(!checked.note(Recheck::DifferentDevice).contains("EXAMPLE"));
        }
    }
}
