// SPDX-License-Identifier: GPL-3.0-or-later
//! One of the jobs that a mouse or a keyboard does for noCUE. Each of them is opened and closed on its own, and all of them share the device.
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
};

use nocue_core::{
    color::Rgb,
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, LedZone, LightingDevice, Measured, MeterDevice},
    key::{KeyDevice, KeyEvent, KeyInfo},
    limit::Limit,
    option::{DeviceOption, OptionValue},
    state::DeviceKind,
};

use crate::{
    model::Model,
    unit::{Link, OWN_TIME, Unit},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Lights,
    Keys,
    Meter,
}

impl Role {
    /// Whether such a device has this job at all.
    pub fn fits(self, model: &Model, is_by_cable: bool) -> bool {
        match self {
            Self::Lights => model.shines(is_by_cable),
            Self::Keys => model.shines(is_by_cable) && model.has_keys(),
            Self::Meter => model.has_battery,
        }
    }
}

pub(crate) struct Share {
    unit: Arc<Unit>,
    role: Role,
    is_closed: AtomicBool,
}

impl Share {
    /// For a unit that has been joined.
    pub fn new(unit: Arc<Unit>, role: Role) -> Self {
        Self { unit, role, is_closed: AtomicBool::new(false) }
    }

    /// The settings of a device are shown only once: with its lights, or with its battery if noCUE leaves the lights alone.
    pub fn has_options(&self) -> bool {
        let shines = self.unit.problem.is_none() && self.unit.model.shines(matches!(self.unit.link, Link::Cable { .. }));
        self.role == if shines { Role::Lights } else { Role::Meter }
    }

    fn with<T>(&self, call: impl FnOnce(&Unit) -> DeviceResult<T>) -> DeviceResult<T> {
        if self.is_closed.load(SeqCst) {
            return Err(DeviceError::lost(format!("The {} has been closed.", self.unit.model.name)));
        }
        let result = call(&self.unit);
        if result.as_ref().is_err_and(DeviceError::is_lost) {
            // So that its other jobs do not go on with a connection that is dead.
            self.unit.fail();
        }
        result
    }
}

impl Device for Share {
    fn identity(&self) -> &DeviceIdentity {
        &self.unit.identity
    }

    fn kind(&self) -> Option<DeviceKind> {
        Some(self.unit.model.kind())
    }

    fn close(&self) {
        if self.is_closed.swap(true, SeqCst) {
            return;
        }
        let limit = Limit::time_only(OWN_TIME);
        match self.role {
            Role::Lights => _ = self.unit.go_dark(&limit),
            Role::Keys => {
                self.unit.drop_keys(&limit);
                self.unit.wake();
            }
            Role::Meter => {}
        }
        self.unit.leave();
    }

    fn options(&self) -> Vec<DeviceOption> {
        if self.has_options() { self.unit.options() } else { Vec::new() }
    }

    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        if !self.has_options() {
            return Err(DeviceError::not_allowed(format!("The settings of the {} are somewhere else.", self.unit.model.name)));
        }
        self.with(|unit| unit.set_option(id, value, limit))
    }
}

impl LightingDevice for Share {
    fn zones(&self) -> &[LedZone] {
        &self.unit.face.zones
    }

    fn led_count(&self) -> usize {
        self.unit.face.lights.len()
    }

    fn max_fps(&self) -> u32 {
        if matches!(self.unit.link, Link::Cable { .. }) { 30 } else { 25 }
    }

    fn show(&self, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        self.with(|unit| unit.show(frame, limit))
    }

    fn release(&self, limit: &Limit) -> DeviceResult<()> {
        self.with(|unit| unit.go_dark(limit))
    }
}

impl KeyDevice for Share {
    fn keys(&self) -> &[KeyInfo] {
        &self.unit.face.keys
    }

    fn needs_hands(&self) -> bool {
        self.unit.model.needs_hands()
    }

    fn take_keys(&self, ids: &BTreeSet<String>, limit: &Limit) -> DeviceResult<()> {
        self.with(|unit| unit.take_keys(ids, limit))
    }

    fn next_key(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        self.with(|unit| unit.next_key(&self.is_closed, limit))
    }
}

impl MeterDevice for Share {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        self.with(|unit| unit.battery(limit))
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.close();
    }
}
