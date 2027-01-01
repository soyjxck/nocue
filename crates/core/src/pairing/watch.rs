// SPDX-License-Identifier: GPL-3.0-or-later
//! Guide the owner's physical RF shortcut. Only the receiver driver can identify
//! a changed peer, so a connection, a wake or a changed PID alone never suffices.
//! https://www.corsair.com/us/en/explorer/gamer/keyboards/k70-core-tkl-wireless/
//! https://www.corsair.com/us/en/explorer/gamer/keyboards/vanguard-96-wireless/
//! https://www.corsair.com/us/en/explorer/gamer/keyboards/vanguard-air-99/
use super::{Model, model};
use crate::{
    ipc::ServiceEvent,
    sensor::SensorKind,
    state::{CoolingStatus, DeviceKind, SystemState},
};
use std::time::Duration;

const START: Duration = Duration::from_secs(8);
const SILENCE: Duration = Duration::from_secs(5);
const WINDOW: Duration = Duration::from_secs(120);
pub const LOST: &str = "The service stream stopped or fell behind. Check the receiver and start a new watch.";
pub const ROSTER: &str = "A single readable receiver list is required. Check the original adapter and its paired devices.";
pub const CHANGED: &str = "The receiver or its paired devices changed unexpectedly. Stop and check the pairing manually.";
pub const CURRENT: &str = "A link or recent pairing already exists. Check the connection before trying again.";
pub const TIMEOUT: &str = "No new online pairing was confirmed within two minutes. Check the receiver and test the keyboard.";

#[derive(Clone, Copy)]
pub struct Target {
    model: &'static Model,
    receiver: &'static str,
}

impl Target {
    pub fn new(pid: u16) -> Option<Self> {
        // K65 PLUS requires inserting the adapter during pairing, losing the baseline.
        let receiver = match pid {
            0x2B02 => "SLIPSTREAM receiver",
            0x2B0F | 0x2B21 => "SLIPSTREAM V2 receiver",
            _ => return None,
        };
        Some(Self { model: model(pid)?, receiver })
    }

    pub fn model(self) -> &'static Model {
        self.model
    }
}

#[derive(Eq, PartialEq)]
struct Report {
    receiver: String,
    slot: Option<u8>,
    connected: bool,
    verified: Option<bool>,
}

// Unlike the diagnostic snapshot, a live guide must stop on *any* unknown
// slot, conflicting reading or extra peer, including a peer of another kind.
fn inspect(state: &SystemState, target: &Target) -> Result<Report, &'static str> {
    if state.firmware.paused.is_some() || state.firmware.problem.is_some() || state.cooling == CoolingStatus::Blocked {
        return Err("Resolve firmware pauses, service problems and competing device tools before pairing.");
    }
    let mut receivers = state.devices.iter().filter(|d| d.id.starts_with("receiver:") && d.parent.is_none());
    let device = receivers.next().ok_or(ROSTER)?;
    if receivers.next().is_some()
        || device.kind != DeviceKind::Accessory
        || device.name != target.receiver
        || !device.connected
        || device.problem.is_some()
        || device.id == "receiver:"
    {
        return Err(ROSTER);
    }
    let prefix = format!("{}/radio.", device.id);
    let mut paired = None;
    let mut peer = None;
    let mut flag = None;
    let mut count = 0usize;
    for sensor in &state.sensors {
        let Some(key) = sensor.id.strip_prefix(&prefix) else { continue };
        count += 1;
        let on = match (sensor.kind, state.values.get(&sensor.id).copied()) {
            (SensorKind::Switch, Some(0.0)) => false,
            (SensorKind::Switch, Some(1.0)) => true,
            _ => return Err(ROSTER),
        };
        if key == "paired" {
            if paired.replace(on).is_some() {
                return Err(ROSTER);
            }
            continue;
        }
        let (entry, key) = match key.strip_prefix("new.") {
            Some(key) => (&mut flag, key),
            None => (&mut peer, key),
        };
        let (slot, product) = key.split_once('.').ok_or(ROSTER)?;
        let [n @ b'1'..=b'7'] = slot.as_bytes() else { return Err(ROSTER) };
        if product.len() != 4
            || !product.bytes().all(|b| b.is_ascii_hexdigit())
            || u16::from_str_radix(product, 16).ok() != Some(target.model.pid)
            || entry.replace((n - b'0', on)).is_some()
        {
            return Err(ROSTER);
        }
    }
    if paired != Some(peer.is_some())
        || flag.is_some_and(|(n, _)| peer.map(|(p, _)| p) != Some(n))
        || state.values.keys().filter(|key| key.starts_with(&prefix)).count() != count
    {
        return Err(ROSTER);
    }
    Ok(Report {
        receiver: device.id.clone(),
        slot: peer.map(|(n, _)| n),
        connected: peer.is_some_and(|(_, on)| on),
        verified: flag.map(|(_, yes)| yes),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    Checking,
    Ready,
    Observed,
    Confirmed(u8),
    Stopped(&'static str),
}

/// Feed only successive service events, with their original arrival times. A
/// timer may expire a watch but cannot supply a baseline or confirm a device.
pub struct Watch {
    target: Target,
    baseline: Option<(Duration, Report)>,
    armed: Option<Duration>,
    pending: Option<u8>,
    last: Duration,
    deadline: Duration,
    progress: Progress,
}

impl Watch {
    pub fn new(target: Target, now: Duration) -> Self {
        Self {
            target,
            baseline: None,
            armed: None,
            pending: None,
            last: now,
            deadline: now.saturating_add(START),
            progress: Progress::Checking,
        }
    }

    pub fn progress(&self) -> Progress {
        self.progress
    }

    pub fn until(&self) -> Duration {
        self.deadline.min(self.last.saturating_add(SILENCE))
    }

    pub fn remaining(&self, now: Duration) -> Duration {
        self.deadline.saturating_sub(now)
    }

    pub fn poll(&mut self, now: Duration) -> Progress {
        if !matches!(self.progress, Progress::Stopped(_) | Progress::Confirmed(_)) && now >= self.until() {
            self.progress = Progress::Stopped(if self.armed.is_some() && now >= self.deadline { TIMEOUT } else { LOST });
        }
        self.progress
    }

    pub fn hear(&mut self, event: &ServiceEvent, at: Duration, now: Duration) -> Progress {
        if matches!(self.poll(now), Progress::Stopped(_) | Progress::Confirmed(_)) {
            return self.progress;
        }
        let state = match event {
            ServiceEvent::Config(_) | ServiceEvent::Key(_) => return self.progress,
            ServiceEvent::Connected if self.baseline.is_none() => return self.progress,
            ServiceEvent::State(s) => s,
            _ => {
                self.progress = Progress::Stopped(LOST);
                return self.progress;
            }
        };
        self.progress = self.observe(state, at, now).unwrap_or_else(Progress::Stopped);
        self.progress
    }

    fn observe(&mut self, state: &SystemState, at: Duration, now: Duration) -> Result<Progress, &'static str> {
        if at < self.last || self.baseline.is_some() && at == self.last || at > now || now.saturating_sub(at) >= SILENCE {
            return Err(LOST);
        }
        self.last = at;
        let report = inspect(state, &self.target)?;
        let Some((start, initial)) = &self.baseline else {
            if report.connected || report.verified.is_some() {
                return Err(CURRENT);
            }
            self.baseline = Some((at, report));
            return Ok(Progress::Checking);
        };
        let Some(ready) = self.armed else {
            // The first event may replay a cached service state. Wait for a
            // second unchanged reading before showing the physical shortcut.
            if report != *initial {
                return Err(CHANGED);
            }
            if at.saturating_sub(*start) < Duration::from_secs(1) {
                return Ok(Progress::Checking);
            }
            self.armed = Some(now);
            self.deadline = now.saturating_add(WINDOW);
            return Ok(Progress::Ready);
        };
        if at <= ready || report.receiver != initial.receiver || initial.slot.is_some() && initial.slot != report.slot {
            return Err(CHANGED);
        }
        match (self.pending, report.slot, report.verified) {
            (None, _, None) if report == *initial => Ok(Progress::Ready),
            (None, _, None) if report.connected => Err(CURRENT),
            (None, Some(slot), Some(false)) => {
                self.pending = Some(slot);
                Ok(Progress::Observed)
            }
            (Some(slot), Some(same), Some(verified)) if slot == same => {
                Ok(if verified && report.connected { Progress::Confirmed(slot) } else { Progress::Observed })
            }
            _ => Err(CHANGED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_persistent_adapter_shortcuts_are_verifiable() {
        for m in super::super::MODELS {
            assert_eq!(Target::new(m.pid).is_some(), matches!(m.pid, 0x2B02 | 0x2B0F | 0x2B21));
        }
        assert!(Target::new(0xFFFF).is_none());
    }

    #[test]
    fn timer_cannot_advance_a_watch_and_events_cannot_revive_expired_watches() {
        let mut watch = Watch::new(Target::new(0x2B02).unwrap(), Duration::from_secs(20));
        assert_eq!(watch.poll(Duration::from_secs(24)), Progress::Checking);
        assert_eq!(watch.until(), Duration::from_secs(25));
        assert_eq!(watch.poll(Duration::from_secs(25)), Progress::Stopped(LOST));
        assert_eq!(watch.hear(&ServiceEvent::Connected, Duration::from_secs(26), Duration::from_secs(26)), Progress::Stopped(LOST));
    }

    #[test]
    fn an_event_already_queued_before_the_click_cannot_prime_the_guide() {
        let mut watch = Watch::new(Target::new(0x2B02).unwrap(), Duration::from_secs(20));
        let event = ServiceEvent::State(Default::default());
        assert_eq!(watch.hear(&event, Duration::from_secs(19), Duration::from_secs(20)), Progress::Stopped(LOST));
    }
}
