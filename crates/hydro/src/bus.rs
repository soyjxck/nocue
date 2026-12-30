// SPDX-License-Identifier: GPL-3.0-or-later
// liquidctl driver/hydro_platinum.py (connect, _sequence) and issue 274,
// Jonas Malaco and contributors, GPL-3.0-or-later.
use std::{
    collections::HashMap,
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use nocue_core::{
    device::{DeviceError, DeviceResult},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
};
use nocue_hid::SharedMutex;

use crate::models::{product, supported};

// Custody must see stable distinct ids even for two identical pumps that
// have no serial number. Only the USB location hash leaves this module.
fn location(info: &HidInfo) -> String {
    let hash = info.path.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b.to_ascii_lowercase())).wrapping_mul(0x100000001b3));
    format!("{:04X}-{hash:016X}", info.product_id)
}

#[derive(Default)]
pub(super) struct Port {
    busy: AtomicBool,
    previous: AtomicU8,
    failed: Mutex<Option<Instant>>,
    closed: Mutex<Option<Instant>>,
}

pub(super) const PAUSE: Duration = Duration::from_millis(500);
const MAX_PATHS: usize = 128;

// Share reservations and sequence history across family restarts. A stream of
// previously unseen paths must not leave an unbounded process-wide history.
#[derive(Default)]
struct Ports(HashMap<String, Arc<Port>>);

impl Ports {
    fn get(&mut self, path: &str, now: Instant) -> DeviceResult<Arc<Port>> {
        let key = path.to_ascii_lowercase();
        if let Some(p) = self.0.get(&key) {
            return Ok(p.clone());
        }
        if self.0.len() >= MAX_PATHS {
            // Only the table can hand out new references, and the table is
            // locked. Never forget a live handle, an in-flight operation, or
            // a recently closed session that cannot safely restart at one.
            let oldest = self
                .0
                .iter()
                .filter_map(|(key, p)| {
                    if Arc::strong_count(p) != 1 {
                        return None;
                    }
                    let closed = (*p.closed.lock().unwrap_or_else(PoisonError::into_inner))?;
                    (now.saturating_duration_since(closed) >= PAUSE).then_some((closed, key))
                })
                .min()
                .map(|(_, key)| key.clone());
            let old = oldest.ok_or_else(|| DeviceError::timeout("Too many Hydro connections are still in use. Try again later."))?;
            self.0.remove(&old);
        }
        Ok(self.0.entry(key).or_default().clone())
    }
}

pub(super) fn port(info: &HidInfo) -> DeviceResult<Arc<Port>> {
    static PORTS: LazyLock<Mutex<Ports>> = LazyLock::new(Mutex::default);
    PORTS.lock().unwrap_or_else(PoisonError::into_inner).get(&info.path, Instant::now())
}

impl Port {
    pub fn next(&self) -> u8 {
        self.previous.load(Ordering::Acquire) % 31 + 1
    }

    pub fn accepted(&self, sequence: u8) {
        self.previous.store(sequence, Ordering::Release);
    }

    pub fn uncertain(&self) {
        self.previous.store(0, Ordering::Release);
        *self.failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    }
}

struct Reservation(Arc<Port>);

impl Reservation {
    fn take(info: &HidInfo) -> DeviceResult<Self> {
        let p = port(info)?;
        if p.busy.swap(true, Ordering::AcqRel) {
            return Err(DeviceError::not_allowed("This Hydro cooler is already open. Close the other connection first."));
        }
        let held = Self(p);
        if held.0.failed.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(|t| t.elapsed() < PAUSE) {
            return Err(DeviceError::timeout("The Hydro cooler needs a pause before reconnecting."));
        }
        Ok(held)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        *self.0.closed.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        self.0.busy.store(false, Ordering::Release);
    }
}

pub(super) struct Bus {
    pub hid: Arc<dyn HidSystem>,
    pub mutex: Arc<SharedMutex>,
}

impl HidSystem for Bus {
    fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
        let mut infos = self.hid.enumerate(vendor)?;
        for info in &mut infos {
            if product(info).is_some() && info.serial.as_deref().is_none_or(|s| s.trim().is_empty()) {
                info.serial = Some(location(info));
            }
        }
        Ok(infos)
    }

    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        supported(info)?;
        // Model::take would be too late. The second handle must never exist.
        let held = Reservation::take(info)?;
        // Other Corsair devices share this mutex, including noCUE's own
        // lighting. Allow a short exchange to finish before declaring it busy.
        // HidSystem::open takes no caller deadline, so bound the wait here.
        let wait = Duration::from_millis(100);
        let _guard = self
            .mutex
            .acquire(wait, &Limit::time_only(wait), &AtomicBool::new(false))?
            .ok_or_else(|| DeviceError::timeout("Hydro cooler busy. Close other control software."))?;
        let mut original = info.clone();
        if original.serial.as_ref() == Some(&location(info)) {
            original.serial = None;
        }
        let inner = self.hid.open(&original)?;
        if !inner.info().path.eq_ignore_ascii_case(&info.path)
            || inner.info().product_id != info.product_id
            || supported(inner.info()).is_err()
        {
            inner.close();
            return Err(DeviceError::lost("The Hydro cooler changed while it was being opened."));
        }
        Ok(Box::new(Reserved { inner, _held: held }))
    }
}

// Voice holds this until the last in-flight operation has returned, even if
// another thread has already cancelled the handle. Drop the handle first.
struct Reserved {
    inner: Box<dyn HidConnection>,
    _held: Reservation,
}

impl HidConnection for Reserved {
    fn info(&self) -> &HidInfo {
        self.inner.info()
    }
    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.inner.write(report, limit)
    }
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        self.inner.read(report, limit)
    }
    fn discard_input(&self) -> DeviceResult<()> {
        self.inner.discard_input()
    }
    fn set_feature(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.inner.set_feature(report, limit)
    }
    fn get_feature(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<()> {
        self.inner.get_feature(report, limit)
    }
    fn close(&self) {
        self.inner.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_bounded_without_losing_live_or_recent_sequences() {
        let mut ports = Ports::default();
        let now = Instant::now();
        let live = ports.get("active", now).unwrap();
        live.accepted(9);
        for i in 1..MAX_PATHS {
            let p = ports.get(&i.to_string(), now).unwrap();
            p.accepted(12);
            *p.closed.lock().unwrap() = Some(now);
        }
        assert!(ports.get("new", now).is_err());
        assert_eq!(ports.get("2", now).unwrap().next(), 13);
        let next = now + PAUSE;
        for i in 0..MAX_PATHS - 1 {
            let p = ports.get(&format!("other-{i}"), next).unwrap();
            assert_eq!(p.next(), 1);
            *p.closed.lock().unwrap() = Some(next);
        }
        assert_eq!(ports.0.len(), MAX_PATHS);
        assert_eq!(ports.get("ACTIVE", next).unwrap().next(), 10);
        assert!(ports.get("new", next).is_err());
    }
}
