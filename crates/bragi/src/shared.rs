// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{SoftwareMode, Wire};
use nocue_core::{
    device::{DeviceError, DeviceMode, DeviceResult},
    limit::Limit,
};
use std::{
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    thread,
    time::Duration,
};

/// One per physical target. Keep this object with the family and clone it for each job.
/// A battery reader can use `wire()` directly. Lighting and other active jobs hold a `Job` instead.
pub struct SharedDevice {
    wire: Wire,
    mode: SoftwareMode,
    users: Mutex<usize>,
}

impl SharedDevice {
    pub fn new(wire: Wire, mode: SoftwareMode) -> Arc<Self> {
        Arc::new(Self { wire, mode, users: Mutex::new(0) })
    }
    pub fn wire(&self) -> &Wire {
        &self.wire
    }

    fn lock(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, usize>> {
        loop {
            self.wire.check(limit)?;
            match self.users.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1).min(limit.remaining())),
            }
        }
    }
    pub fn acquire(self: &Arc<Self>, limit: &Limit) -> DeviceResult<Job> {
        let mut users = self.lock(limit)?;
        if *users == 0
            && let Err(e) = self.wire.call(limit).software(self.mode)
        {
            // The mode may already have changed. A stop must not prevent the handback.
            let _ = self.wire.call(&Limit::time_only(Duration::from_millis(500))).set_mode(DeviceMode::Onboard);
            return Err(e);
        }
        *users = users.checked_add(1).ok_or_else(|| DeviceError::not_allowed("Too many users of this device."))?;
        Ok(Job { device: self.clone(), active: true })
    }
}

/// Keep one for as long as the task needs software mode. Prefer an explicit release so a failure is visible.
pub struct Job {
    device: Arc<SharedDevice>,
    active: bool,
}
impl Job {
    pub fn wire(&self) -> &Wire {
        self.device.wire()
    }
    pub fn release(mut self, limit: &Limit) -> DeviceResult<()> {
        self.end(limit)
    }
    fn end(&mut self, limit: &Limit) -> DeviceResult<()> {
        if !self.active {
            return Ok(());
        }
        let mut users = self.device.lock(limit)?;
        self.active = false;
        *users = users.saturating_sub(1);
        if *users == 0 {
            self.device.wire.call(limit).set_mode(DeviceMode::Onboard)?;
        }
        Ok(())
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        if self.active {
            let _ = self.end(&Limit::time_only(Duration::from_millis(500)));
        }
    }
}
