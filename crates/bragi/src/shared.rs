// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{SoftwareMode, Wire};
use nocue_core::{
    device::{DeviceError, DeviceResult, Fault},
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
    fn hand_back(&self, limit: &Limit) -> DeviceResult<()> {
        // A lost mode write and a lost confirmation both leave ownership uncertain.
        // Keep the user count locked throughout, with at most three writes in the caller's budget.
        for left in [3, 2] {
            self.wire.check(limit)?;
            let attempt = limit.at_most(limit.remaining() / left);
            match self.wire.call(&attempt).hand_back_once() {
                Err(e) if matches!(e.fault, Fault::Timeout | Fault::BadReply) => {}
                result => return result,
            }
        }
        self.wire.call(limit).hand_back_once()
    }

    pub fn acquire(self: &Arc<Self>, limit: &Limit) -> DeviceResult<Job> {
        let mut users = self.lock(limit)?;
        if *users == 0
            && let Err(e) = self.wire.call(limit).software(self.mode)
        {
            // The mode may already have changed. A stop must not prevent the handback.
            if !e.is_lost() {
                let _ = self.hand_back(&limit.cleanup(Duration::from_millis(500)));
            }
            return Err(e);
        }
        *users = users.checked_add(1).ok_or_else(|| DeviceError::not_allowed("Too many users of this device."))?;
        Ok(Job { device: self.clone(), cleanup: Some(limit.clone()) })
    }
}

/// Keep one for as long as the task needs software mode. Prefer an explicit release so a failure is visible.
pub struct Job {
    device: Arc<SharedDevice>,
    // A live job retains the stop signal in case it is dropped without an explicit release.
    cleanup: Option<Limit>,
}
impl Job {
    pub fn wire(&self) -> &Wire {
        self.device.wire()
    }
    pub fn release(mut self, limit: &Limit) -> DeviceResult<()> {
        self.cleanup = Some(limit.clone());
        self.end(limit, limit)
    }
    fn end(&mut self, lock_limit: &Limit, limit: &Limit) -> DeviceResult<()> {
        let mut users = self.device.lock(lock_limit)?;
        self.cleanup = None;
        *users = users.saturating_sub(1);
        if *users == 0 {
            self.device.hand_back(limit)?;
        }
        Ok(())
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        if let Some(limit) = self.cleanup.take() {
            // Retire the user even if control was transferred. The original stop still gates all I/O.
            let local = Limit::time_only(Duration::from_millis(500));
            let _ = self.end(&local, &limit.cleanup(local.remaining()));
        }
    }
}
