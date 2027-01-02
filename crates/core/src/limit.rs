// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crate::device::{DeviceError, DeviceResult};

/// Asks loops and device calls to come to an end. All clones share one state, and it never goes back.
#[derive(Clone, Default, Debug)]
pub struct Stop(Arc<Shared>);

#[derive(Default, Debug)]
struct Shared {
    requested: AtomicBool,
    yielded: AtomicBool,
    lock: Mutex<()>,
    changed: Condvar,
}

impl Stop {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn request(&self) {
        let _held = self.0.lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.0.requested.store(true, Ordering::SeqCst);
        self.0.changed.notify_all();
    }

    pub fn is_requested(&self) -> bool {
        self.0.requested.load(Ordering::SeqCst)
    }

    /// Revoke this loop's permission to issue commands, including any delayed rollback.
    /// The supervisor now owns the decision to rescue or leave the device alone.
    pub fn yield_control(&self) {
        self.0.yielded.store(true, Ordering::SeqCst);
        self.request();
    }

    pub fn has_yielded(&self) -> bool {
        self.0.yielded.load(Ordering::SeqCst)
    }

    /// Sleeps, but not past a request. True when a stop was requested.
    pub fn wait(&self, time: Duration) -> bool {
        let held = self.0.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self.0.changed.wait_timeout_while(held, time, |()| !self.is_requested());
        self.is_requested()
    }
}

/// Bounds one device call: how long it may take, and what may end it early. Every blocking call in noCUE takes one.
#[derive(Clone, Debug)]
pub struct Limit {
    deadline: Instant,
    stop: Option<Stop>,
    cleanup: bool,
}

impl Limit {
    /// Whether cancellation by the caller is possible.
    pub fn has_stop(&self) -> bool {
        self.stop.is_some()
    }

    pub fn new(time: Duration, stop: &Stop) -> Self {
        Self { deadline: Instant::now() + time, stop: Some(stop.clone()), cleanup: false }
    }

    /// Ends only by time. For handing the cooler back, which must not be cut short by the stop that asks for it.
    pub fn time_only(time: Duration) -> Self {
        Self { deadline: Instant::now() + time, stop: None, cleanup: false }
    }

    /// Fresh time for rollback, even on ordinary stop or timeout. A transfer of
    /// ownership still cancels the rollback, including one already in progress.
    #[must_use]
    pub fn cleanup(&self, time: Duration) -> Self {
        Self { deadline: Instant::now() + time, stop: self.stop.clone(), cleanup: true }
    }

    /// The same stop, and at most `time` from now.
    #[must_use]
    pub fn at_most(&self, time: Duration) -> Self {
        Self { deadline: self.deadline.min(Instant::now() + time), ..self.clone() }
    }

    /// Zero once the time is up.
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.as_ref().is_some_and(|stop| stop.has_yielded() || (!self.cleanup && stop.is_requested()))
    }

    /// Call this before every step that takes time.
    pub fn check(&self) -> DeviceResult<()> {
        if self.is_stopped() {
            Err(DeviceError::stopped())
        } else if self.remaining().is_zero() {
            Err(DeviceError::timeout("The device did not answer in time."))
        } else {
            Ok(())
        }
    }
}
