// SPDX-License-Identifier: GPL-3.0-or-later
// kodiakdirus/OpenLinkHub docs/icue-protocol-findings.md, "Surface calibration on the Scimitar" (GPL-3.0-or-later).
//! The mouse moves through calibration itself. Only listen for progress after a live request.
//! A cancelled mouse may keep reporting progress. Do not rearm it in the same session.
use super::{Link, Settings, Unit, ask, lock_within, settings};
use nocue_core::{
    device::{DeviceError, DeviceMode, DeviceResult, Fault},
    limit::Limit,
    option::{Choice, DeviceOption, OptionKind, OptionValue},
};
use std::{
    hash::{BuildHasher, Hasher, RandomState},
    time::{Duration, Instant},
};

pub(crate) const CALIBRATION: &str = "surface.calibration";
const WINDOW: Duration = Duration::from_secs(120);
const UNKNOWN: &str = "Calibration not confirmed";

pub(super) enum Calibration {
    Ready(String),
    Running { cancel: String, deadline: Instant, tenths: u16, complete: bool },
    Ended(&'static str),
}

// The host persists option changes. Only a choice from this live control session will ever fit.
// The displayed value always stays neutral so even removing a saved choice does nothing.
fn choice_id(action: &str) -> String {
    format!("{action}.{:016x}", RandomState::new().build_hasher().finish())
}

impl Calibration {
    pub(super) fn option(&self) -> DeviceOption {
        let (status, action) = match self {
            Self::Ready(start) => ("Ready".into(), Some((start, "Start and move in a spiral"))),
            Self::Running { cancel, tenths, .. } => (format!("Move in a spiral ({}%)", tenths / 10), Some((cancel, "Cancel calibration"))),
            Self::Ended(message) => ((*message).into(), None),
        };
        let mut choices = vec![Choice { id: "status".into(), name: status }];
        if let Some((id, name)) = action {
            choices.push(Choice { id: id.clone(), name: name.into() });
        }
        let value = OptionValue::Choice("status".into());
        DeviceOption {
            id: CALIBRATION.into(),
            name: "Surface calibration".into(),
            group: "Sensor".into(),
            kind: OptionKind::Choice(choices),
            value: value.clone(),
            usual: value,
            // Calibration changes the mouse's lift setting. Kept options are excluded from scenes.
            is_kept: true,
            reopens: false,
        }
    }

    pub(super) fn hear(&mut self, event: u8, value: u16) {
        let Self::Running { tenths, complete, deadline, .. } = self else { return };
        if Instant::now() >= *deadline || *complete {
            return;
        }
        match event {
            1 if value <= 1000 && value >= *tenths && value.is_multiple_of(50) => *tenths = value,
            3 if value == 1000 => *complete = true,
            _ => {}
        }
    }
}

impl Unit {
    pub(super) fn calibration_for(&self, settings: &Settings) -> Option<Calibration> {
        let info = self.cable_info()?;
        let Link::Cable { events: Some(events) } = &self.link else { return None };
        if (info.vendor_id, info.product_id) != (0x1B1C, 0x1BDB)
            || (info.usage_page, info.usage, info.interface) != (0xFF42, 1, Some(1))
            || (info.input_len, info.output_len) != (65, 65)
            || events.product_id != info.product_id
            || events.serial != info.serial
            || events.input_len < 6
            || !matches!(self.dpi.as_slice(), [(0x20, 100..=26_000)])
            || !matches!(settings.choice("lift.height"), Some("low" | "medium" | "high" | "calibrated"))
        {
            return None;
        }
        Some(Calibration::Ready(choice_id("start")))
    }

    pub(super) fn calibrating(&self) -> bool {
        matches!(self.state().calibration, Some(Calibration::Running { .. }))
    }

    pub(super) fn calibrate(&self, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let invalid = || DeviceError::not_allowed("Choose a current calibration action with the mouse connected by cable.");
        let control = lock_within(&self.control, limit)?;
        if !self.is_ours() || control.as_ref().is_none_or(|c| c.ear.is_none()) {
            return Err(invalid());
        }
        let OptionValue::Choice(id) = value else { return Err(invalid()) };
        let start = match &self.state().calibration {
            Some(Calibration::Ready(start)) if id == start => true,
            Some(Calibration::Running { cancel, .. }) if id == cancel => false,
            _ => return Err(invalid()),
        };
        if !start {
            return self.finish_calibration(true, limit);
        }
        // Consume the choice even when a preflight read fails. Never turn a retry into a new start.
        self.state().calibration = Some(Calibration::Ended(UNKNOWN));
        let wire = self.wire(limit)?;
        if wire.call(limit).mode()? != DeviceMode::Software
            || !matches!(ask::<1>(wire, 6, limit)?, Some([2..=4 | 6]))
            || !matches!(ask::<2>(wire, 0x20, limit)?.map(u16::from_le_bytes), Some(100..=26_000))
        {
            return Err(invalid());
        }
        self.state().calibration =
            Some(Calibration::Running { cancel: choice_id("cancel"), deadline: Instant::now() + WINDOW, tenths: 0, complete: false });
        if let Err(error) = wire.call(limit).scimitar_calibration(true) {
            if matches!(error.fault, Fault::Timeout | Fault::BadReply) {
                // A missing or incomplete acknowledgement need not mean a lost start.
                let _ = self.finish_calibration(true, &Limit::time_only(super::OWN_TIME));
            }
            self.state().calibration = Some(Calibration::Ended(UNKNOWN));
            return Err(error);
        }
        Ok(())
    }

    // Never wait on the control lock from the event thread. A simultaneous release must be able to join it.
    pub(crate) fn check_calibration(&self, now: Instant, limit: &Limit) {
        if !self.calibrating() {
            return;
        }
        let Ok(_control) = self.control.try_lock() else { return };
        let cancel = match &self.state().calibration {
            Some(Calibration::Running { complete: true, .. }) => false,
            Some(Calibration::Running { deadline, .. }) if now >= *deadline => true,
            _ => return,
        };
        let _ = self.finish_calibration(cancel, limit);
    }

    // Called under the control lock. Retire the action before any I/O, including cancellation.
    fn finish_calibration(&self, cancel: bool, limit: &Limit) -> DeviceResult<()> {
        self.state().calibration = Some(Calibration::Ended(UNKNOWN));
        if self.wire.call(limit).mode()? != DeviceMode::Software {
            return Err(DeviceError::not_allowed("The mouse left software mode during calibration."));
        }
        if cancel {
            self.wire.call(limit).scimitar_calibration(false)?;
        }
        if !self.is_open() || !self.is_ours() {
            return Ok(());
        }
        self.apply_dpi(limit)?;
        let register = self.state().settings.find("lift.height").and_then(|item| item.register);
        if let Some(register) = register
            && let Some(value) = settings::read(register, &self.wire, limit)?
        {
            let calibrated = value == OptionValue::Choice("calibrated".into());
            let mut state = self.state();
            state.settings.refresh_lift(value);
            state.calibration = Some(Calibration::Ended(match (cancel, calibrated) {
                (true, _) => "Cancellation requested",
                (false, true) => "Calibrated",
                _ => UNKNOWN,
            }));
        }
        Ok(())
    }

    pub(super) fn end_calibration(&self, limit: &Limit) {
        if self.calibrating() {
            // Leave the rest of the budget for the handback even if the mouse stops answering.
            let _ = self.finish_calibration(true, &limit.at_most(limit.remaining() / 2));
        }
        self.state().calibration = None;
    }
}
