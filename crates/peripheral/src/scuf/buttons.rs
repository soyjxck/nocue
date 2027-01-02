// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/scufenvisionpro{W,WU,V2W,V2WU}/*.go, loadKeyAssignments,
// setupKeyAssignment, backendListener, triggerKeyAssignment and src/devices/scufdongle{,V2}/*.go,
// backendListener and setDeviceStatus. Nikola Jurkovic, GPL-3.0-or-later.
//! Only extra buttons can report to the signed-in user's app. No controller emulation.
//! A controller must start with every slot handled by firmware. A stale or unreadable
//! routing table cannot be replaced. A separate listener watches for loss of the app.
use std::{
    collections::{BTreeSet, VecDeque},
    sync::{Arc, Condvar, Mutex, PoisonError, Weak},
    time::{Duration, Instant},
};

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found},
    hid::HidSystem,
    key::{KeyChange, KeyDevice, KeyEvent, KeyInfo},
    limit::Limit,
    option::Options,
    state::DeviceKind,
};

use super::{
    Meter, ScufFamily, lock_within,
    protocol::{BUTTONS, Link, unconfirmed},
};
use crate::{
    REAL,
    ear::{Ear, Listener},
    lock,
};

pub(super) const RELEASE: Duration = Duration::from_millis(500);
const EXTRA: [(u8, &str); 11] =
    [(18, "P1"), (19, "P2"), (20, "P3"), (21, "P4"), (22, "S1"), (23, "S2"), (26, "G1"), (27, "G2"), (28, "G3"), (29, "G4"), (30, "G5")];

struct KeyFamily(Arc<ScufFamily>);

impl ScufFamily {
    /// Register alongside the same family's meter. Only live, consenting meters can lend buttons.
    pub fn keys(self: &Arc<Self>) -> Arc<dyn Family<dyn KeyDevice>> {
        Arc::new(KeyFamily(self.clone()))
    }
}

impl Family<dyn KeyDevice> for KeyFamily {
    fn name(&self) -> &str {
        "SCUF controller buttons"
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        let mut found = Vec::new();
        for meter in self.0.meters.all() {
            let Ok(state) = meter.state.try_lock() else { continue };
            if state.settings.as_ref().is_some_and(|s| s.buttons) && meter.wire.is_open() {
                found.push(Found { id: meter.identity.id.clone(), name: meter.identity.name.clone(), parent: None, is_tested: false });
            }
        }
        found.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(found)
    }

    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn KeyDevice>>> {
        let Some(meter) = self.0.meters.all().into_iter().find(|meter| meter.identity.id == id) else { return Ok(None) };
        let mut state = lock_within(&meter.state, limit)?;
        if !state.settings.as_ref().is_some_and(|s| s.buttons) || state.assignments.events.upgrade().is_some() {
            return Ok(None);
        }
        meter.wire.check(limit)?;
        state.assignments.retry(&meter.wire, &limit.at_most(RELEASE))?;
        let events = Arc::new(Events {
            meter: Arc::downgrade(&meter),
            target: meter.wire.target(),
            ear: Mutex::default(),
            pending: Mutex::default(),
            changed: Condvar::new(),
        });
        state.assignments.events = Arc::downgrade(&events);
        drop(state);
        let keys = EXTRA
            .iter()
            .map(|&(_, name)| KeyInfo { id: name.to_ascii_lowercase(), name: name.into(), usual: None, is_dial: false, place: None })
            .collect();
        Ok(Some(Arc::new(Buttons { meter, events, hid: self.0.hid.clone(), keys })))
    }
}

fn disconnected() -> DeviceError {
    DeviceError::lost("The controller button session ended.")
}

fn routes(mask: u32) -> [u8; 32] {
    let mut map = [1; 32];
    for (bit, _) in EXTRA {
        if mask & (1 << bit) != 0 {
            map[usize::from(bit)] = 0;
        }
    }
    map
}

#[derive(Default)]
pub(super) struct Assignments {
    events: Weak<Events>,
    mask: u32,
    // An unacknowledged transition may have left either exact table active.
    previous: u32,
    until: Option<Instant>,
}

impl Assignments {
    fn owns(&self, events: &Events) -> bool {
        std::ptr::eq(self.events.as_ptr(), events)
    }

    fn change(&mut self, link: &Link, mask: u32, limit: &Limit) -> DeviceResult<()> {
        if mask == self.mask {
            return Ok(());
        }
        link.onboard(limit)?;
        let actual = link.read(&BUTTONS, limit)?;
        if actual != routes(self.mask) {
            return Err(unconfirmed());
        }
        self.previous = self.mask;
        // A missing acknowledgement can mean the new map is already in use.
        self.mask = mask;
        if let Err(e) = link.write(&BUTTONS, &routes(mask), limit) {
            let _ = self.restore(link, &limit.cleanup(RELEASE));
            return Err(e);
        }
        self.previous = 0;
        Ok(())
    }

    // Never undo another program's change. Only restore our own confirmed routing bytes.
    fn restore(&mut self, link: &Link, limit: &Limit) -> DeviceResult<()> {
        if self.mask == 0 && self.previous == 0 {
            return Ok(());
        }
        link.onboard(limit)?;
        let current = link.read(&BUTTONS, limit)?;
        if current != [1; 32] {
            if current != routes(self.mask) && current != routes(self.previous) {
                return Err(unconfirmed());
            }
            link.write(&BUTTONS, &[1; 32], limit)?;
        }
        self.mask = 0;
        self.previous = 0;
        Ok(())
    }

    pub(super) fn retry(&mut self, link: &Link, limit: &Limit) -> DeviceResult<()> {
        if self.events.upgrade().is_none() {
            self.restore(link, limit)?;
        }
        Ok(())
    }

    pub(super) fn end(&mut self, link: &Link, limit: &Limit) -> DeviceResult<()> {
        if let Some(events) = self.events.upgrade() {
            events.stop();
            // Never send a handback to whoever might now occupy an empty receiver slot.
            if lock(&events.pending).offline {
                self.mask = 0;
                self.previous = 0;
            }
        }
        self.events = Weak::new();
        self.until = None;
        self.restore(link, limit)
    }
}

struct Buttons {
    meter: Arc<Meter>,
    events: Arc<Events>,
    hid: Arc<dyn HidSystem>,
    keys: Vec<KeyInfo>,
}

impl Device for Buttons {
    fn identity(&self) -> &DeviceIdentity {
        &self.meter.identity
    }

    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::Accessory)
    }

    fn close(&self) {
        self.events.stop();
        let limit = Limit::time_only(RELEASE);
        if let Ok(mut state) = lock_within(&self.meter.state, &limit)
            && state.assignments.owns(&self.events)
        {
            let _ = state.assignments.end(&self.meter.wire, &limit);
        }
    }
}

impl Drop for Buttons {
    fn drop(&mut self) {
        self.close();
    }
}

impl KeyDevice for Buttons {
    fn keys(&self) -> &[KeyInfo] {
        &self.keys
    }

    fn needs_hands(&self) -> bool {
        true
    }

    fn take_keys(&self, ids: &BTreeSet<String>, limit: &Limit) -> DeviceResult<()> {
        let mut mask = 0;
        for id in ids {
            let Some(&(bit, _)) = EXTRA.iter().find(|(_, name)| name.to_ascii_lowercase() == *id) else {
                return Err(DeviceError::not_allowed("Choose a paddle, side button or G key."));
            };
            mask |= 1 << bit;
        }
        let mut state = lock_within(&self.meter.state, limit)?;
        self.meter.wire.check(limit)?;
        if !state.assignments.owns(&self.events) || lock(&self.events.pending).stopped {
            return Err(disconnected());
        }
        if mask != 0 && state.assignments.mask == 0 {
            // Listen only while the app has a job. Use the same command collection as the
            // reference's backendListener, never the ordinary gamepad or keyboard collection.
            let port = self.hid.open(self.meter.wire.info())?;
            if port.info() != self.meter.wire.info() {
                port.close();
                return Err(disconnected());
            }
            let listener: Arc<dyn Listener> = self.events.clone();
            *lock(&self.events.ear) = Some(Ear::start(port, Arc::downgrade(&listener))?);
        }
        if let Err(e) = state.assignments.change(&self.meter.wire, mask, limit) {
            let _ = state.assignments.end(&self.meter.wire, &limit.cleanup(RELEASE));
            return Err(e);
        }
        if mask == 0 {
            self.events.silence();
        }
        state.assignments.until = (mask != 0).then(|| Instant::now() + REAL.hands);
        let mut pending = lock(&self.events.pending);
        if pending.stopped {
            drop(pending);
            let _ = state.assignments.end(&self.meter.wire, &limit.cleanup(RELEASE));
            return Err(disconnected());
        }
        // A job can change with the signed-in user. Do not replay queued presses for
        // another assignment. Still release buttons that were already reported down.
        pending.queue.clear();
        pending.mask = mask;
        let held = pending.down;
        pending.down = pending.delivered;
        pending.update(held);
        self.events.changed.notify_all();
        Ok(())
    }

    fn next_key(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        {
            let mut state = lock_within(&self.meter.state, limit)?;
            self.meter.wire.check(limit)?;
            if !state.assignments.owns(&self.events) {
                return Err(disconnected());
            }
            if state.assignments.mask != 0 {
                state.assignments.until = Some(Instant::now() + REAL.hands);
            }
        }
        let mut pending = lock(&self.events.pending);
        loop {
            if pending.stopped {
                return Err(disconnected());
            }
            if let Some(event) = pending.queue.pop_front() {
                let bit = 1 << EXTRA[event.key].0;
                match event.change {
                    KeyChange::Down => pending.delivered |= bit,
                    KeyChange::Up => pending.delivered &= !bit,
                    KeyChange::Clicked => {}
                }
                return Ok(Some(event));
            }
            if limit.remaining().is_zero() {
                return Ok(None);
            }
            limit.check()?;
            let wait = limit.remaining().min(Duration::from_millis(50));
            pending = self.events.changed.wait_timeout(pending, wait).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

#[derive(Default)]
struct Pending {
    stopped: bool,
    offline: bool,
    mask: u32,
    down: u32,
    delivered: u32,
    queue: VecDeque<KeyEvent>,
}

impl Pending {
    fn update(&mut self, value: u32) {
        let pressed = value & self.mask;
        for (key, &(bit, _)) in EXTRA.iter().enumerate() {
            if (pressed ^ self.down) & (1 << bit) == 0 {
                continue;
            }
            if self.queue.len() >= 128 {
                // The host releases all held keys on a lost session. Never silently lose an Up.
                self.stopped = true;
                return;
            }
            let change = if pressed & (1 << bit) == 0 { KeyChange::Up } else { KeyChange::Down };
            self.queue.push_back(KeyEvent { key, change });
        }
        self.down = pressed;
    }
}

struct Events {
    meter: Weak<Meter>,
    target: u8,
    ear: Mutex<Option<Ear>>,
    pending: Mutex<Pending>,
    changed: Condvar,
}

impl Events {
    fn silence(&self) {
        // Ear's drop closes just the read handle. This can run on the listener itself.
        drop(lock(&self.ear).take());
    }

    fn stop(&self) {
        lock(&self.pending).stopped = true;
        self.silence();
        self.changed.notify_all();
    }
}

impl Listener for Events {
    fn hear(&self, report: &[u8]) {
        if report.len() != 64 {
            return;
        }
        if self.target == 1 && matches!(report, [3, 0 | 1, 1, 0x36, 0, 0, ..]) {
            let mut pending = lock(&self.pending);
            pending.offline = true;
            pending.stopped = true;
            self.changed.notify_all();
        } else if report.starts_with(&[3, self.target, 2]) {
            let mut pending = lock(&self.pending);
            if !pending.stopped {
                pending.update(u32::from_le_bytes([report[3], report[4], report[5], report[6]]));
                self.changed.notify_all();
            }
        }
    }

    fn tick(&self) {
        let Some(meter) = self.meter.upgrade() else { return };
        let Ok(mut state) = meter.state.try_lock() else { return };
        if !state.assignments.owns(self) {
            return;
        }
        if lock(&self.pending).offline {
            *lock(&meter.sample) = (Instant::now(), vec![]);
            let _ = meter.revoke(&mut state, &Limit::time_only(RELEASE));
        } else if state.assignments.until.is_some_and(|t| Instant::now() >= t) || lock(&self.pending).stopped {
            let _ = state.assignments.end(&meter.wire, &Limit::time_only(RELEASE));
        }
    }

    fn lost(&self) {
        self.stop();
        self.tick();
    }
}
