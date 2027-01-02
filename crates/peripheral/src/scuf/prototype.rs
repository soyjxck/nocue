// SPDX-License-Identifier: GPL-3.0-or-later
//! Only fake controllers exercise editing. The public meter never offers consent or settings.
use std::sync::Arc;

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Fault, Measured, MeterDevice},
    limit::Limit,
    option::{DeviceOption, OptionValue, Options},
    state::DeviceKind,
};

use super::{
    Meter, ScufFamily, buttons,
    settings::{self, ACCESS, LOCKED, Settings},
};
use crate::{lock, unit::lock_within};

pub(super) struct State {
    permit: String,
    monitor_only: bool,
    pub(super) settings: Option<Settings>,
    pub(super) assignments: buttons::Assignments,
}

impl Default for State {
    fn default() -> Self {
        Self { permit: settings::permit(), monitor_only: false, settings: None, assignments: buttons::Assignments::default() }
    }
}

struct Prototype(Arc<Meter>);

impl ScufFamily {
    // Saved settings never authorise a new connection.
    pub(crate) fn open_prototype(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        Ok(self.connect(id, limit)?.map(|meter| Arc::new(Prototype(meter)) as Arc<dyn MeterDevice>))
    }
}

impl Device for Prototype {
    fn identity(&self) -> &DeviceIdentity {
        self.0.identity()
    }

    fn kind(&self) -> Option<DeviceKind> {
        self.0.kind()
    }

    fn close(&self) {
        let limit = Limit::time_only(buttons::RELEASE);
        if let Ok(mut state) = lock_within(&self.0.state, &limit) {
            let _ = self.0.revoke(&mut state, &limit);
        }
        self.0.close();
    }

    fn options(&self) -> Vec<DeviceOption> {
        let state = lock(&self.0.state);
        if state.monitor_only {
            return Vec::new();
        }
        let mut options = vec![settings::consent(&state.permit, state.settings.is_some())];
        if let Some(settings) = &state.settings {
            options.extend(settings.options());
        }
        options
    }

    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let mut state = lock_within(&self.0.state, limit)?;
        self.0.wire.check(limit)?;
        let denied = || DeviceError::not_allowed("Allow changes for this controller connection first.");
        if id == ACCESS {
            let OptionValue::Choice(choice) = value else { return Err(denied()) };
            if choice == LOCKED {
                return self.0.revoke(&mut state, limit);
            }
            if state.monitor_only || choice != &state.permit {
                return Err(denied());
            }
            if state.settings.is_none() {
                match Settings::discover(&self.0.wire, limit) {
                    Ok(Some(settings)) => state.settings = Some(settings),
                    Ok(None) => {
                        state.monitor_only = true;
                        return Err(DeviceError::not_allowed("This controller only supports battery monitoring in onboard mode."));
                    }
                    Err(e) => {
                        state.permit = settings::permit();
                        return Err(e);
                    }
                }
            }
            return Ok(());
        }
        let settings = state.settings.as_mut().ok_or_else(denied)?;
        let result = settings.change(&self.0.wire, id, value, limit);
        if result.as_ref().is_err_and(|e| e.fault != Fault::NotAllowed) {
            let _ = self.0.revoke(&mut state, &limit.cleanup(buttons::RELEASE));
        }
        result
    }
}

impl Meter {
    pub(super) fn revoke(&self, state: &mut State, limit: &Limit) -> DeviceResult<()> {
        state.settings = None;
        state.permit = settings::permit();
        state.assignments.end(&self.wire, limit)
    }
}

impl MeterDevice for Prototype {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let mut state = lock_within(&self.0.state, limit)?;
        self.0.wire.check(limit)?;
        // A key session may have ended while the radio was silent. Keep the battery
        // available and retry only our own outstanding handback.
        if let Err(e) = state.assignments.retry(&self.0.wire, &limit.at_most(buttons::RELEASE))
            && (e.is_lost() || e.fault == Fault::Stopped)
        {
            return Err(e);
        }
        let values = self.0.read(limit)?;
        if values.is_empty() && self.0.wire.child.is_some() && state.settings.is_some() {
            let _ = self.0.revoke(&mut state, limit);
        }
        Ok(values)
    }
}
