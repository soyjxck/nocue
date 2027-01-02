// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    chain::{Chain, duties},
    lighting::Lighting,
    time_warp::Applied,
};
use nocue_bragi::{File, Wire};
use nocue_core::{
    color::Rgb,
    device::{
        CoolingChannel, CoolingDevice, CoolingReading, Device, DeviceError, DeviceIdentity, DeviceMode, DeviceResult, Duties, LedZone,
        LightingDevice,
    },
    limit::Limit,
    option::{DeviceOption, OptionValue},
};
use nocue_custody::Seat;
use std::{
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Session {
    last_read: Option<Instant>,
    first_probe: Option<u8>,
    ready: bool,
    warp: Applied,
}

impl Session {
    fn interrupt(&mut self) {
        self.last_read = None;
        self.ready = false;
        self.warp.interrupt();
    }
}

pub(super) struct Hub {
    wire: Wire,
    seat: Seat,
    identity: DeviceIdentity,
    chain: Chain,
    lighting: Lighting,
    /// Serialises mode, cooling and occasional changes to the effect table. RGB frames yield between packets.
    session: Mutex<Session>,
    last_frame: Mutex<Option<Instant>>,
}
impl Hub {
    pub fn new(wire: Wire, seat: Seat, identity: DeviceIdentity, chain: Chain, lighting: Lighting) -> Self {
        // take() has already sent the full-speed packet.
        let session = Mutex::new(Session { ready: true, ..Session::default() });
        Self { wire, seat, identity, chain, lighting, session, last_frame: Mutex::new(None) }
    }
    fn lock(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, Session>> {
        loop {
            self.wire.check(limit)?;
            match self.session.try_lock() {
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
        self.lighting.options()
    }
    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        self.wire.check(limit)?;
        // Apply edits together with the next RGB frame. The cooling loop never needs to
        // reset LED power, even when a user edits several settings at once.
        self.lighting.change(id, value)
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
    fn is_unidentified_port(&self, index: u8) -> bool {
        self.chain.items.iter().any(|item| item.index == index && item.unidentified)
    }
    fn has_coolant(&self) -> bool {
        self.chain.items.iter().any(|i| i.model.coolant())
    }
    fn mode(&self, limit: &Limit) -> DeviceResult<DeviceMode> {
        let mut session = self.lock(limit)?;
        let mode = self.wire.call(limit).mode()?;
        if mode == DeviceMode::Onboard {
            session.interrupt();
        }
        Ok(mode)
    }
    fn set_mode(&self, mode: DeviceMode, limit: &Limit) -> DeviceResult<()> {
        let mut session = self.lock(limit)?;
        // Invalidate the stream even if the reply is lost. Handback must never wait for
        // cosmetic cleanup. After re-entry, restore lighting only after the motor write.
        session.interrupt();
        match mode {
            DeviceMode::Software => self.seat.take(),
            DeviceMode::Onboard => self.seat.leave(),
        }
        let stamp = self.seat.stamp();
        self.wire.call(limit).set_mode(mode)?;
        if mode == DeviceMode::Onboard {
            self.seat.confirm(stamp);
        } else {
            session.ready = self.channels().is_empty();
        }
        Ok(())
    }
    fn read(&self, limit: &Limit) -> DeviceResult<CoolingReading> {
        let mut session = self.lock(limit)?;
        let mut call = self.wire.call(limit);
        self.chain.verify(&call.discover(File::DEVICES)?)?;
        let stale = session.last_read.take().is_none_or(|t| t.elapsed() > Duration::from_secs(2));
        let mut result = self.chain.sample(&mut call, stale, &mut session.first_probe)?;
        self.chain.read_supply(&self.wire, limit, &mut result);
        session.last_read = Some(Instant::now());
        Ok(result)
    }
    fn set_duties(&self, requested: &Duties, limit: &Limit) -> DeviceResult<Duties> {
        self.wire.check(limit)?;
        let (held, packet) = duties(self.channels(), requested)?;
        let mut session = self.lock(limit)?;
        let mut call = self.wire.call(limit);
        // A moved fan can now occupy the old position of a pump, or vice versa. Never send the
        // previous chain's duties to the new one. Even a full-speed packet might now address a PSU.
        self.chain.verify(&call.discover(File::DEVICES)?)?;
        if !held.is_empty() {
            call.passing(File::DUTIES, &packet)?;
            session.ready = true;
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
        if frame.len() != self.lighting.count {
            return Err(DeviceError::not_allowed("The number of colours must match the LINK LEDs."));
        }
        let Ok(mut last) = self.last_frame.try_lock() else { return Ok(()) };
        let Ok(mut session) = self.session.try_lock() else { return Ok(()) };
        if !session.ready || last.is_some_and(|t| t.elapsed() < Duration::from_nanos(1_000_000_000u64.div_ceil(30))) {
            return Ok(());
        }
        let (bytes, pending) = self.lighting.encode(frame, &session.warp);
        if let Some(table) = pending {
            session.warp.send(table, &self.chain, &self.wire, limit)?;
        }
        drop(session);
        let start = Instant::now();
        if self.wire.frame(File::RGB, &bytes, limit)? {
            *last = Some(start);
        }
        Ok(())
    }
}
