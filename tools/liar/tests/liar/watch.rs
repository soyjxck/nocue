// SPDX-License-Identifier: GPL-3.0-or-later
//! Observe from outside the driver. Checking elapsed time only on return
//! would leave the test stuck on the very case we most want to reproduce.
use super::{models::Model, transport::Stage};
use nocue_core::{device::DeviceResult, limit::Limit};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

pub static CALLS: AtomicUsize = AtomicUsize::new(0);
pub static OPENS: AtomicUsize = AtomicUsize::new(0);
pub static PANICS: AtomicUsize = AtomicUsize::new(0);
const GRACE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug)]
struct Waiting {
    seed: u64,
    model: Model,
    stage: Stage,
    name: &'static str,
    due: Instant,
}
#[derive(Clone, Default)]
pub struct Slot(Arc<Mutex<Option<Waiting>>>);

impl Slot {
    pub fn inspect(&self) {
        let current = *self.0.lock().unwrap();
        if let Some(w) = current
            && Instant::now() > w.due
        {
            panic!(
                "deadline exceeded on {} for {:?} {:04x} seed {} {:?} (including {:?} grace)",
                w.name, w.model.kind, w.model.pid, w.seed, w.stage, GRACE
            );
        }
    }
    pub fn describe(&self) -> String {
        format!("{:?}", *self.0.lock().unwrap())
    }
}

pub struct Lane<'a> {
    pub slot: &'a Slot,
    pub other: &'a Slot,
    pub seed: u64,
    pub model: Model,
    pub stage: Stage,
}

impl Lane<'_> {
    pub fn timed<R>(&self, name: &'static str, ms: u64, action: impl FnOnce(&Limit) -> R) -> R {
        let duration = Duration::from_millis(ms);
        let due = Instant::now() + duration + GRACE;
        *self.slot.0.lock().unwrap() = Some(Waiting { seed: self.seed, model: self.model, stage: self.stage, name, due });
        let result = action(&Limit::time_only(duration));
        self.slot.inspect();
        *self.slot.0.lock().unwrap() = None;
        CALLS.fetch_add(1, Relaxed);
        result
    }
    pub fn call<R>(&self, name: &'static str, ms: u64, action: impl FnOnce(&Limit) -> DeviceResult<R>) -> Option<R> {
        match self.timed(name, ms, action) {
            Ok(value) => Some(value),
            Err(e) => {
                safe(&e.message);
                None
            }
        }
    }
}

pub fn safe(s: &str) {
    let lower = s.to_lowercase();
    assert!(!lower.contains("zlie") && !lower.contains("badcafe"), "reply or path copied into {s:?}");
}
pub fn id(s: &str) {
    assert!(!s.is_empty() && !s.contains(['/', '\\']) && !s.chars().any(char::is_control), "invalid id {s:?}");
    safe(s);
}
