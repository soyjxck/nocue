// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    chain::{Chain, duties},
    lighting::Lighting,
};
use nocue_bragi::{File, Wire};
use nocue_core::{
    color::Rgb,
    device::{
        CoolingChannel, CoolingDevice, CoolingReading, Device, DeviceIdentity, DeviceMode, DeviceResult, Duties, LedZone, LightingDevice,
    },
    limit::Limit,
    option::DeviceOption,
};
use nocue_custody::Seat;
use std::{
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    thread,
    time::{Duration, Instant},
};

pub(super) struct Hub {
    wire: Wire,
    seat: Seat,
    identity: DeviceIdentity,
    chain: Chain,
    lighting: Lighting,
    /// Serialises non-lighting operations. The wire itself interleaves colour traffic one packet at a time.
    last_read: Mutex<Option<Instant>>,
    last_frame: Mutex<Option<Instant>>,
}
impl Hub {
    pub fn new(wire: Wire, seat: Seat, identity: DeviceIdentity, chain: Chain, lighting: Lighting) -> Self {
        Self { wire, seat, identity, chain, lighting, last_read: Mutex::new(None), last_frame: Mutex::new(None) }
    }
    fn lock(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, Option<Instant>>> {
        loop {
            self.wire.check(limit)?;
            match self.last_read.try_lock() {
                Ok(lock) => return Ok(lock),
                Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1).min(limit.remaining())),
            }
        }
    }
}
impl Device for Hub {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn options(&self) -> Vec<DeviceOption> {
        self.lighting.options.clone()
    }
    fn close(&self) {
        self.seat.leave();
        self.wire.close();
    }
}
impl CoolingDevice for Hub {
    fn channels(&self) -> &[CoolingChannel] {
        &self.chain.channels
    }
    fn has_coolant(&self) -> bool {
        self.chain.items.iter().any(|i| i.model.coolant())
    }
    fn mode(&self, limit: &Limit) -> DeviceResult<DeviceMode> {
        let _guard = self.lock(limit)?;
        self.wire.call(limit).mode()
    }
    fn set_mode(&self, mode: DeviceMode, limit: &Limit) -> DeviceResult<()> {
        let mut last = self.lock(limit)?;
        *last = None;
        match mode {
            DeviceMode::Software => self.seat.take(),
            DeviceMode::Onboard => self.seat.leave(),
        }
        let stamp = self.seat.stamp();
        self.wire.call(limit).set_mode(mode)?;
        if mode == DeviceMode::Onboard {
            self.seat.confirm(stamp);
        }
        Ok(())
    }
    fn read(&self, limit: &Limit) -> DeviceResult<CoolingReading> {
        let mut last = self.lock(limit)?;
        let mut call = self.wire.call(limit);
        self.chain.verify(&call.discover(File::DEVICES)?)?;
        let stale = last.take().is_none_or(|t| t.elapsed() > Duration::from_secs(2));
        let mut result = self.chain.sample(&mut call, stale)?;
        self.chain.read_supply(&self.wire, limit, &mut result);
        *last = Some(Instant::now());
        Ok(result)
    }
    fn set_duties(&self, requested: &Duties, limit: &Limit) -> DeviceResult<Duties> {
        self.wire.check(limit)?;
        let (held, packet) = duties(self.channels(), requested)?;
        let _guard = self.lock(limit)?;
        let mut call = self.wire.call(limit);
        // A moved fan can now occupy the old position of a pump, or vice versa. Never send the
        // previous chain's duties to the new one. Even a full-speed packet might now address a PSU.
        self.chain.verify(&call.discover(File::DEVICES)?)?;
        if !held.is_empty() {
            call.passing(File::DUTIES, &packet)?;
        }
        Ok(held)
    }
    fn lights(self: Arc<Self>) -> Option<Arc<dyn LightingDevice>> {
        if self.lighting.count == 0 { None } else { Some(self) }
    }
}
impl LightingDevice for Hub {
    fn zones(&self) -> &[LedZone] {
        &self.lighting.zones
    }
    fn led_count(&self) -> usize {
        self.lighting.count
    }
    fn max_fps(&self) -> u32 {
        30
    }
    fn show(&self, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        self.wire.check(limit)?;
        let bytes = self.lighting.encode(frame)?;
        let Ok(mut last) = self.last_frame.try_lock() else { return Ok(()) };
        if last.is_some_and(|t| t.elapsed() < Duration::from_nanos(1_000_000_000u64.div_ceil(30))) || self.last_read.try_lock().is_err() {
            return Ok(());
        }
        let start = Instant::now();
        if self.wire.frame(File::RGB, &bytes, limit)? {
            *last = Some(start);
        }
        Ok(())
    }
}
