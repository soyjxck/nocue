// SPDX-License-Identifier: GPL-3.0-or-later
use crate::supervisor::{Reason, Supervisor};
use nocue_core::{limit::Stop, screen::WallClock};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
static HOST: OnceLock<Arc<Supervisor>> = OnceLock::new();
pub fn priority() {}
pub fn terminate() {
    std::process::abort()
}
pub fn active_session() -> u32 {
    rustix::process::geteuid().as_raw()
}
pub fn callback(f: impl FnOnce(&Arc<Supervisor>)) {
    if let Some(h) = HOST.get() {
        f(h)
    }
}
pub fn introduce(host: Arc<Supervisor>) -> Result<(), String> {
    HOST.set(host).map_err(|_| "Already running".into())
}
/// Whether whoever started this process has turned the signal off for it.
fn is_ignored(signal: i32) -> bool {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let mask = status.lines().find_map(|line| line.strip_prefix("SigIgn:"));
    mask.and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok()).is_some_and(|mask| mask & (1 << (signal - 1)) != 0)
}

pub struct Events(signal_hook::iterator::Handle);
impl Events {
    pub fn register(_: bool) -> Result<Self, String> {
        use signal_hook::{
            consts::{SIGHUP, SIGINT, SIGTERM},
            iterator::Signals,
        };
        let mut signals = Signals::new([SIGTERM, SIGINT]).map_err(|e| e.to_string())?;
        // The terminal is gone. Whoever started this with `nohup` wants it to go on even then.
        if !is_ignored(SIGHUP) {
            signals.add_signal(SIGHUP).map_err(|e| e.to_string())?;
        }
        let handle = signals.handle();
        crate::spawn("shutdown", move || {
            if signals.forever().next().is_some() {
                callback(|h| {
                    h.halt(Reason::ConsoleClose);
                })
            }
        })?;
        Ok(Self(handle))
    }
}
impl Drop for Events {
    fn drop(&mut self) {
        self.0.close()
    }
}
pub struct Event;
impl Event {
    pub fn new(_: bool) -> Option<Self> {
        None
    }
    pub fn set(&self) {}
}
pub struct Timer;
impl Timer {
    pub fn new() -> Self {
        Self
    }
    pub fn pause(&self, d: Duration, stop: &Stop, _: Option<&Event>) {
        stop.wait(d);
    }
}
pub fn wall_clock() -> WallClock {
    use chrono::{Datelike, Local, Timelike};
    let t = Local::now();
    WallClock {
        year: t.year() as u16,
        month: t.month() as u8,
        day: t.day() as u8,
        weekday: t.weekday().num_days_from_sunday() as u8,
        hour: t.hour() as u8,
        minute: t.minute() as u8,
        second: t.second() as u8,
        millisecond: t.timestamp_subsec_millis() as u16,
    }
}
