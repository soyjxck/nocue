// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{SECOND, ms};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub(crate) struct Clock {
    start: Instant,
    #[cfg(test)]
    fake: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
}

impl Clock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            #[cfg(test)]
            fake: None,
        }
    }
    pub fn now(&self) -> Duration {
        #[cfg(test)]
        if let Some(t) = &self.fake {
            return ms(t.load(std::sync::atomic::Ordering::SeqCst));
        }
        self.start.elapsed()
    }
    #[cfg(test)]
    pub fn manual() -> Self {
        Self { fake: Some(Default::default()), ..Self::new() }
    }
    #[cfg(test)]
    pub fn advance(&self, millis: u64) {
        if let Some(t) = &self.fake {
            t.fetch_add(millis, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

#[derive(Default)]
pub(crate) struct Retry {
    next: Duration,
    delay: Duration,
}
impl Retry {
    pub fn ready(&self, now: Duration) -> bool {
        now >= self.next
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    /// Nothing is wrong, there is only nothing to do yet.
    pub fn later(&mut self, now: Duration, delay: Duration) {
        *self = Self { next: now.saturating_add(delay), delay: Duration::ZERO };
    }
    pub fn failed(&mut self, now: Duration) {
        self.delay = self.delay.saturating_mul(2).clamp(SECOND, ms(30_000));
        self.next = now.saturating_add(self.delay);
    }
}

// Keep phase under normal load, skip missed frames after a stall.
pub(crate) fn next(due: Duration, interval: Duration, now: Duration) -> Duration {
    let missed = now.saturating_sub(due).as_nanos().checked_div(interval.as_nanos()).unwrap_or_default();
    let count = u32::try_from(missed).unwrap_or(u32::MAX);
    if count == u32::MAX {
        return now.saturating_add(interval);
    }
    due.saturating_add(interval.saturating_mul(count + 1))
}

pub(crate) fn period(fps: u32, cap: u32) -> Duration {
    Duration::from_secs_f64(1.0 / f64::from(fps.clamp(1, cap)))
}
