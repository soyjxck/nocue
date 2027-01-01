// SPDX-License-Identifier: GPL-3.0-or-later
// Fan registers and fixed-mode readback from Linux drivers/hwmon/corsair-psu.c, Wilken Gottwalt, GPL-2.0-or-later.
// Fan commands and model IDs from liquidctl driver/corsair_hid_psu.py, Jonas Malaco and contributors, GPL-3.0-or-later.
// Product strings from OpenLinkHub src/devices/psuhid/psuhid.go, Nikola Jurkovic, GPL-3.0-or-later.
//! Never enter fixed mode. The documented sequence changes mode *before*
//! setting duty. A crash between the two could leave a stale request active.
use std::{
    hash::{BuildHasher, Hasher, RandomState},
    sync::{Mutex, atomic::Ordering},
    time::{Duration, Instant},
};

use nocue_core::{
    device::{DeviceError, DeviceResult, Measured},
    limit::Limit,
    option::{Choice, DeviceOption, OptionKind, OptionValue},
    sensor::SensorKind::{Load, Speed, Switch},
};

use super::{MAX_RPM, Model, OPTIONAL_WINDOW, TIME, Wire, conflict, linear11, reading};
use crate::curve::Curve;

pub(crate) const FAN_ACTION: &str = "psu.fanAction";
const KEEP: &str = "keep";
// The meter worker normally polls every second. Do not resume an old
// session after an extended gap, even if the duty happens to be unchanged.
const MAX_GAP: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Status {
    Unknown,
    Automatic,
    Manual(Option<f64>),
}

#[derive(Clone, Copy)]
pub(super) struct Sample {
    status: Status,
    exact: bool,
    checked_rpm: Option<f64>,
    fixed: Option<u8>,
}

impl Sample {
    pub(super) fn add_readings(&self, readings: &mut Vec<Measured>) {
        let manual = match self.status {
            Status::Unknown => return,
            Status::Automatic => false,
            Status::Manual(_) => true,
        };
        readings.push(reading("fan.manual", "Manual fan control", Switch, f64::from(manual)));
        if let Status::Manual(Some(duty)) = self.status {
            readings.push(reading("fan.duty", "Requested fan duty", Load, duty));
            if self.exact
                && let Some(rpm) = self.checked_rpm
            {
                // Show the speed from inside the verified request, even when the
                // earlier tachometer reading was different or unavailable.
                if let Some(speed) = readings.iter_mut().find(|m| m.id == "fan.rpm") {
                    speed.value = rpm;
                } else {
                    readings.push(reading("fan.rpm", "Fan speed", Speed, rpm));
                }
                readings.push(reading("fan.zeroAtDuty", "Zero RPM at fixed duty", Switch, f64::from(rpm == 0.0)));
            }
        }
    }

    // Linux decodes LINEAR11. liquidctl uses the first byte. Preserve the
    // Linux readings but require the exact mode bytes for any fan action.
    fn confirmed(self) -> Status {
        if self.exact { self.status } else { Status::Unknown }
    }

    fn running(self) -> Option<u8> {
        self.fixed.filter(|_| self.exact && self.checked_rpm.is_some_and(|rpm| rpm > 0.0))
    }
}

// Device settings can be saved, restored and undone. Only a choice issued for
// this connection and this fixed request can be used, once. Keep the selected
// value neutral so clearing a setting can never send a command.
struct Offer {
    duty: f64,
    automatic: String,
    full: Option<String>,
    start: Option<String>,
    stop: Option<String>,
    observed: Instant,
}

impl Offer {
    fn new(duty: f64, ready: bool, stop: Option<String>) -> Self {
        let token = RandomState::new().build_hasher().finish();
        Self {
            duty,
            automatic: format!("auto.{token:016x}"),
            full: (duty < 100.0).then(|| format!("full.{token:016x}")),
            start: (ready && stop.is_none()).then(|| format!("boost.{token:016x}")),
            stop,
            observed: Instant::now(),
        }
    }

    fn option(&self) -> DeviceOption {
        let mut choices = vec![
            Choice { id: KEEP.into(), name: if self.stop.is_some() { "Curve boost active" } else { "Leave unchanged" }.into() },
            Choice { id: self.automatic.clone(), name: "Return to PSU control".into() },
        ];
        if let Some(full) = &self.full {
            choices.push(Choice { id: full.clone(), name: "Raise to 100% until changed".into() });
        }
        if let Some(start) = &self.start {
            choices.push(Choice { id: start.clone(), name: "Start curve boost (only raises duty)".into() });
        }
        if let Some(stop) = &self.stop {
            choices.push(Choice { id: stop.clone(), name: "Stop boost and keep last duty".into() });
        }
        let value = OptionValue::Choice(KEEP.into());
        DeviceOption {
            id: FAN_ACTION.into(),
            name: "Existing manual setting".into(),
            group: "Power supply fan".into(),
            kind: OptionKind::Choice(choices),
            value: value.clone(),
            usual: value,
            is_kept: false,
            reopens: false,
        }
    }
}

#[derive(Default)]
pub(super) struct Actions {
    current: Mutex<Option<Offer>>,
}

impl Actions {
    pub(super) fn for_supply(model: &Model, product: &[u8]) -> Option<Self> {
        // The Linux monitoring list includes models outside liquidctl's write support.
        if !matches!(model.pid, 0x1c05..=0x1c08 | 0x1c0a..=0x1c0d | 0x1c1e | 0x1c1f | 0x1c23 | 0x1c27) {
            return None;
        }
        let text = std::str::from_utf8(product).ok()?.trim_end_matches(['\0', ' ']).to_ascii_uppercase();
        let text = text.strip_prefix("CORSAIR ").unwrap_or(&text);
        let name = text.strip_suffix(" PSU").or_else(|| text.strip_suffix(" POWER SUPPLY")).unwrap_or(text);
        name.eq_ignore_ascii_case(model.name.split_whitespace().next()?).then(Self::default)
    }

    // Keep the same choices across ordinary polls. A missed check, a different
    // duty or a long pause retires live consent, even if it looks safe again.
    fn observe(&self, sample: Option<Sample>, ready: bool) -> DeviceResult<Option<String>> {
        let mut current = self.current.lock().map_err(|_| conflict())?;
        let Some(Status::Manual(Some(duty))) = sample.map(Sample::confirmed) else {
            *current = None;
            return Ok(None);
        };
        if let Some(offer) = current.as_mut()
            && offer.duty == duty
            && (offer.start.is_some() || offer.stop.is_some()) == ready
            && offer.observed.elapsed() <= MAX_GAP
        {
            offer.observed = Instant::now();
            return Ok(offer.stop.clone());
        }
        *current = Some(Offer::new(duty, ready, None));
        Ok(None)
    }
}

impl Wire {
    // The duty register can hold a previous request while the PSU is in charge.
    pub(super) fn fan_status(&self, check_rpm: bool, limit: &Limit) -> DeviceResult<Sample> {
        let mode = || self.exchange([3, 0xf0, 0], limit);
        let first = mode()?;
        let mut checked_rpm = None;
        let mut fixed = None;
        let (status, exact) = match first.map(linear11) {
            Some(0.0) => (Status::Automatic, first == Some([0, 0])),
            Some(1.0) => {
                let raw = self.exchange([3, 0x3b, 0], limit)?;
                let mut duty = raw.map(linear11).filter(|d| (0.0..=100.0).contains(d));
                if check_rpm && first == Some([1, 0]) && duty.is_some_and(|d| d > 0.0) {
                    // A matching request on both sides ties the tachometer to this duty.
                    // Never infer a stall, particularly during spin-up or zero-RPM mode.
                    checked_rpm = self.value(0x90, limit)?.filter(|v| (0.0..=MAX_RPM).contains(v));
                    let last = self.exchange([3, 0x3b, 0], limit)?;
                    if last.map(linear11) != duty {
                        duty = None;
                    } else if raw == last
                        && let Some([percent @ 30..=100, 0]) = raw
                    {
                        // For boosts require agreement between byte and LINEAR11
                        // interpretations, including on the second duty read.
                        fixed = Some(percent);
                    }
                }
                let last = mode()?;
                let status = if last.map(linear11) == Some(1.0) { Status::Manual(duty) } else { Status::Unknown };
                (status, first == Some([1, 0]) && first == last)
            }
            _ => (Status::Unknown, false),
        };
        self.quiet(limit)?;
        Ok(Sample { status, exact, checked_rpm, fixed })
    }

    pub(super) fn retire_fan(&self) {
        if let Some(actions) = &self.fan
            && let Ok(mut current) = actions.current.lock()
        {
            *current = None;
        }
    }

    pub(crate) fn fan_options(&self, options: &mut Vec<DeviceOption>) {
        if self.closed.load(Ordering::Acquire) || self.sequence.is_poisoned() {
            return;
        }
        if let Ok(curve) = self.curve.lock() {
            options.push(curve.option(self.fan.is_some()));
        }
        if let Some(actions) = &self.fan
            && let Ok(current) = actions.current.lock()
            && let Some(offer) = &*current
        {
            options.push(offer.option());
        }
    }

    pub(crate) fn set_curve(&self, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let _sequence = self.sequence(limit)?;
        // Even a rejected edit invalidates any consent to the previous curve.
        self.retire_fan();
        self.curve.lock().map_err(|_| conflict())?.replace(value)
    }

    // Recheck *both* probes and the tachometer immediately before any
    // increase. The shared mutex stays held through the write and readback.
    fn boost_input(&self, expected: f64, limit: &Limit) -> DeviceResult<f64> {
        self.quiet(limit)?;
        let vrm = self.value(0x8d, limit)?.filter(|v| (1.0..=150.0).contains(v));
        let case = self.value(0x8e, limit)?.filter(|v| (1.0..=125.0).contains(v));
        let (Some(vrm), Some(case)) = (vrm, case) else {
            return Err(DeviceError::bad_reply("Check both power supply temperatures before starting a boost."));
        };
        if self.fan_status(true, limit)?.running().map(f64::from) != Some(expected) {
            return Err(DeviceError::bad_reply("Check the manual fan setting and RPM before starting a boost."));
        }
        Ok(vrm.max(case))
    }

    fn write_fan(&self, command: [u8; 3], after: Status, check_rpm: bool, limit: &Limit) -> DeviceResult<Sample> {
        let mut result = (|| {
            self.exchange(command, limit)?;
            self.quiet(limit)?;
            // An echo alone cannot confirm a change. Never retry or restore
            // an earlier (possibly lower) duty on a disputed connection.
            let sample = self.fan_status(check_rpm, limit)?;
            if sample.confirmed() != after || (check_rpm && sample.running().is_none()) {
                return Err(DeviceError::bad_reply("The power supply did not confirm the change."));
            }
            Ok(sample)
        })();
        if let Err(error) = &mut result {
            error.message.push_str(" The fan setting may have changed. Check the live fan mode and RPM before trying again.");
        }
        result
    }

    pub(super) fn follow_curve(
        &self,
        sample: Option<Sample>,
        curve: &Curve,
        target: Option<u8>,
        readings: &mut Vec<Measured>,
        limit: &Limit,
    ) -> DeviceResult<()> {
        let Some(actions) = &self.fan else { return Ok(()) };
        let duty = sample.and_then(Sample::running).filter(|&d| d < 100);
        let input = duty.zip(target).filter(|_| limit.remaining() >= OPTIONAL_WINDOW);
        let mut session = actions.observe(sample, input.is_some())?;
        if let (Some((before, target)), Some(stop)) = (input, session.as_ref())
            && target > before
        {
            let limit = &limit.at_most(TIME);
            let _guard = self.turn(limit)?;
            let temperature = self.boost_input(f64::from(before), limit)?;
            // Both samples must justify the increase. The last confirmed
            // request becomes the next floor. Cooling never issues a write.
            let next = curve.duty(temperature).ok_or_else(conflict)?.min(target);
            if next > before && (30..=100).contains(&next) {
                let after = self.write_fan([2, 0x3b, next], Status::Manual(Some(f64::from(next))), true, limit)?;
                readings.retain(|m| !matches!(m.id.as_str(), "fan.manual" | "fan.duty" | "fan.zeroAtDuty"));
                after.add_readings(readings);
                session = (next < 100).then(|| stop.clone());
                *actions.current.lock().map_err(|_| conflict())? = Some(Offer::new(f64::from(next), false, session.clone()));
            }
        }
        if curve.enabled() {
            readings.push(reading("fan.curveActive", "Fan curve boost active", Switch, f64::from(session.is_some())));
        }
        Ok(())
    }

    pub(crate) fn change_fan(&self, action: &str, limit: &Limit) -> DeviceResult<()> {
        let invalid = || DeviceError::not_allowed("Choose a current fan action while the power supply is in manual mode.");
        let actions = self.fan.as_ref().ok_or_else(invalid)?;
        let _sequence = self.sequence(limit)?;
        let (duty, command) = {
            let mut current = actions.current.lock().map_err(|_| invalid())?;
            let offer = current.as_ref().ok_or_else(invalid)?;
            if action == KEEP {
                return Ok(());
            }
            if offer.stop.as_deref() == Some(action) {
                *current = Some(Offer::new(offer.duty, false, None));
                return Ok(());
            }
            let command = if action == offer.automatic {
                Some(([2, 0xf0, 0], Status::Automatic))
            } else if offer.full.as_deref() == Some(action) {
                Some(([2, 0x3b, 100], Status::Manual(Some(100.0))))
            } else if offer.start.as_deref() == Some(action) && offer.observed.elapsed() <= MAX_GAP {
                None
            } else {
                return Err(invalid());
            };
            let duty = offer.duty;
            *current = None;
            (duty, command)
        };

        let result = (|| {
            let _guard = self.turn(limit)?;
            let limit = &limit.at_most(TIME);
            if let Some((command, after)) = command {
                self.quiet(limit)?;
                if self.fan_status(false, limit)?.confirmed() != Status::Manual(Some(duty)) {
                    return Err(DeviceError::bad_reply("The power supply fan setting changed. Check its current setting and try again."));
                }
                let sample = self.write_fan(command, after, false, limit)?;
                actions.observe(Some(sample), false)?;
            } else {
                // Arming is read-only. No change until a subsequent complete poll.
                self.boost_input(duty, limit)?;
                let stop = format!("stop.{:016x}", RandomState::new().build_hasher().finish());
                *actions.current.lock().map_err(|_| conflict())? = Some(Offer::new(duty, false, Some(stop)));
            }
            Ok(())
        })();
        if result.as_ref().is_err_and(DeviceError::is_lost) {
            self.close();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_gap_retires_the_session_even_if_the_fan_still_matches() {
        let actions = Actions::default();
        let mut offer = Offer::new(45.0, false, Some("stop.test".into()));
        offer.observed = Instant::now().checked_sub(MAX_GAP + Duration::from_secs(1)).unwrap();
        *actions.current.lock().unwrap() = Some(offer);
        let sample = Sample { status: Status::Manual(Some(45.0)), exact: true, checked_rpm: Some(800.0), fixed: Some(45) };
        assert_eq!(actions.observe(Some(sample), true).unwrap(), None);
        let current = actions.current.lock().unwrap();
        let next = current.as_ref().unwrap();
        assert!(next.stop.is_none());
        assert!(next.start.is_some());
    }
}
