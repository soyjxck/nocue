// SPDX-License-Identifier: GPL-3.0-or-later
//! Dedicated receivers are meters of their own. Register `family.receivers()` as accessories,
//! and the same HeadsetFamily as lights and meters. Only explicit lighting control keeps a headset
//! in software mode. After a crash we cannot rely on a firmware timeout.
#![forbid(unsafe_code)]

mod bragi;
mod classic;
mod family;
mod model;
#[cfg(test)]
mod tests;

pub use family::{HeadsetFamily, ReceiverFamily};
use model::{Model, Series};
use nocue_bragi::{Job, Property, SharedDevice};
use nocue_core::{
    color::Rgb,
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Fault, LedZone, LightingDevice, Measured, MeterDevice},
    hid::HidConnection,
    limit::Limit,
    option::{DeviceOption, OptionKind, OptionValue, Options},
    sensor::SensorKind,
};
use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, TryLockError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

fn battery(value: f64) -> Measured {
    Measured { id: "battery".into(), name: "Battery".into(), kind: SensorKind::Battery, value }
}
fn flag(id: &str, name: &str, on: bool) -> Measured {
    Measured { id: id.into(), name: name.into(), kind: SensorKind::Switch, value: f64::from(on) }
}
fn gone() -> DeviceError {
    DeviceError::lost("The headset is no longer connected.")
}
fn cleanup() -> Limit {
    Limit::time_only(Duration::from_millis(500))
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

enum Transport {
    Bragi(Arc<SharedDevice>),
    Classic(Box<dyn HidConnection>),
}

#[derive(Default)]
struct Stream {
    job: Option<Job>,
    earcups: Option<bool>,
}

struct Headset {
    model: Model,
    transport: Transport,
    stream: Mutex<Stream>,
    closed: AtomicBool,
    lights_open: AtomicBool,
    // Odd while reachable. A stale handle must never act on a newly connected child.
    generation: AtomicU64,
}

impl Headset {
    fn turn(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, Stream>> {
        loop {
            limit.check()?;
            if self.closed.load(Ordering::Acquire) {
                return Err(gone());
            }
            match self.stream.try_lock() {
                Ok(turn) => return Ok(turn),
                Err(TryLockError::Poisoned(p)) => return Ok(p.into_inner()),
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1).min(limit.remaining())),
            }
        }
    }

    // OpenLinkHub headsetdongle.go getDevices and {hs55,hs80max,hs80maxV2,virtuosomax,voidV2}dongle.go
    // initAvailableDevices (GPL-3.0-or-later). No receiver mode change or pairing operation.
    fn probe(&self, limit: &Limit) -> DeviceResult<()> {
        let mut stream = self.turn(limit)?;
        let short = limit.at_most(Duration::from_millis(150));
        let result = match &self.transport {
            Transport::Classic(hid) => classic::status(&**hid, true, &short).map(|v| v.is_some()),
            Transport::Bragi(dev) if self.model.planes() => {
                dev.wire().call(&short).property(Property::read_only(0x12)).map(|id| u16::from_le_bytes(id) == self.model.radio)
            }
            Transport::Bragi(dev) => dev.wire().call(&short).ping().map(|_| true),
        };
        let online = match result {
            Ok(v) => v,
            Err(e) if matches!(e.fault, Fault::Timeout | Fault::BadReply) => false,
            Err(e) => return Err(e),
        };
        limit.check()?;
        if online != self.online() {
            self.generation.fetch_add(1, Ordering::AcqRel);
            if !online {
                let _ = self.release(&mut stream, limit);
            }
        }
        Ok(())
    }

    fn online(&self) -> bool {
        self.generation.load(Ordering::Acquire) % 2 == 1
    }

    fn release(&self, stream: &mut Stream, limit: &Limit) -> DeviceResult<()> {
        limit.check()?;
        if let Some(job) = stream.job.take() {
            job.release(limit)?;
        }
        if stream.earcups == Some(false)
            && let Transport::Classic(hid) = &self.transport
        {
            classic::earcups(&**hid, true, limit)?;
        }
        stream.earcups = None;
        Ok(())
    }

    fn shutdown(&self) {
        let limit = cleanup();
        if let Ok(mut stream) = self.turn(&limit) {
            self.closed.store(true, Ordering::Release);
            let _ = self.release(&mut stream, &limit);
        } else {
            self.closed.store(true, Ordering::Release);
        }
        match &self.transport {
            Transport::Bragi(dev) => dev.wire().close(),
            Transport::Classic(hid) => hid.close(),
        }
    }
}
impl Drop for Headset {
    fn drop(&mut self) {
        if !self.closed.load(Ordering::Acquire) {
            self.shutdown();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Receiver,
    Lights,
    Meter,
}

struct Handle {
    identity: DeviceIdentity,
    role: Role,
    headset: Mutex<Option<Arc<Headset>>>,
    generation: u64,
    zones: Vec<LedZone>,
    options: Mutex<Vec<DeviceOption>>,
}

impl Handle {
    fn target(&self) -> DeviceResult<Arc<Headset>> {
        lock(&self.headset).clone().ok_or_else(gone)
    }
    fn check(&self, dev: &Headset) -> DeviceResult<()> {
        if dev.closed.load(Ordering::Acquire)
            || lock(&self.headset).is_none()
            || (self.role != Role::Receiver && self.generation != dev.generation.load(Ordering::Acquire))
        {
            return Err(gone());
        }
        Ok(())
    }

    fn configure(&self, dev: &Headset, wanted: &Options, limit: &Limit) -> DeviceResult<()> {
        if self.role == Role::Receiver {
            return dev.probe(limit);
        }
        if self.role == Role::Meter && dev.model.lights() {
            return Ok(());
        }
        let mut options = vec![];
        if let Transport::Bragi(device) = &dev.transport {
            let _turn = dev.turn(limit)?;
            self.check(dev)?;
            options = bragi::options(dev.model, device.wire(), limit)?;
            if dev.model.lights() {
                options.push(DeviceOption {
                    id: "lights".into(),
                    name: "Lights by noCUE (mute and volume controls may stop working)".into(),
                    kind: OptionKind::Switch,
                    group: "Headset".into(),
                    value: OptionValue::Switch(false),
                    usual: OptionValue::Switch(false),
                    is_kept: false,
                    reopens: false,
                });
            }
        }
        *lock(&self.options) = options.clone();
        // On MAX either feature excludes the other. Restore the requested off switch first.
        if wanted.get("sidetone") == Some(&OptionValue::Switch(false)) {
            options.sort_by_key(|o| o.id != "sidetone");
        }
        for option in options {
            if let Some(value) = wanted.get(&option.id).filter(|v| option.kind.fits(v) && **v != option.value) {
                match self.set_option(&option.id, value, limit) {
                    Err(e) if e.fault == Fault::NotAllowed => continue,
                    other => other?,
                }
            }
        }
        Ok(())
    }
}

impl Device for Handle {
    fn kind(&self) -> Option<nocue_core::state::DeviceKind> {
        use nocue_core::state::DeviceKind;
        Some(if self.role == Role::Receiver { DeviceKind::Accessory } else { DeviceKind::Headset })
    }

    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn options(&self) -> Vec<DeviceOption> {
        lock(&self.options).clone()
    }
    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let dev = self.target()?;
        let mut stream = dev.turn(limit)?;
        self.check(&dev)?;
        if !lock(&self.options).iter().any(|o| o.id == id && o.kind.fits(value)) {
            return Err(bragi::invalid());
        }
        if id == "lights" {
            if *value == OptionValue::Switch(false) {
                dev.release(&mut stream, limit)?;
            }
        } else if let Transport::Bragi(device) = &dev.transport {
            bragi::change(dev.model, device, id, value, limit)?;
        }
        if let Some(option) = lock(&self.options).iter_mut().find(|o| o.id == id) {
            option.value = value.clone();
        }
        Ok(())
    }
    fn close(&self) {
        let Some(dev) = lock(&self.headset).take() else { return };
        match self.role {
            Role::Receiver => dev.shutdown(),
            Role::Lights => {
                let limit = cleanup();
                if let Ok(mut stream) = dev.turn(&limit) {
                    let _ = dev.release(&mut stream, &limit);
                }
                dev.lights_open.store(false, Ordering::Release);
            }
            Role::Meter => {}
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.close();
    }
}

impl MeterDevice for Handle {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let dev = self.target()?;
        if self.role == Role::Receiver {
            dev.probe(limit)?;
            return Ok(vec![]);
        }
        let _turn = dev.turn(limit)?;
        self.check(&dev)?;
        match &dev.transport {
            Transport::Bragi(device) => bragi::readings(dev.model, device.wire(), limit),
            Transport::Classic(hid) if matches!(dev.model.series, Series::Surround | Series::Hs80Usb) => {
                // No battery or independent lighting. Check the handle without sending any command.
                hid.discard_input()?;
                Ok(vec![])
            }
            Transport::Classic(hid) => classic::status(&**hid, dev.model.wireless(), limit)?.ok_or_else(gone),
        }
    }
}

impl LightingDevice for Handle {
    fn zones(&self) -> &[LedZone] {
        &self.zones
    }
    fn led_count(&self) -> usize {
        self.zones.len()
    }
    fn max_fps(&self) -> u32 {
        if self.zones.len() == 1 { 1 } else { 20 }
    }
    fn show(&self, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        let dev = self.target()?;
        let mut stream = dev.turn(limit)?;
        self.check(&dev)?;
        if frame.len() != self.led_count() {
            return Err(DeviceError::not_allowed("Send one colour for each headset light."));
        }
        match &dev.transport {
            Transport::Classic(hid) => {
                let on = frame.first() != Some(&Rgb::BLACK);
                if stream.earcups != Some(on) {
                    stream.earcups = Some(on);
                    if let Err(e) = classic::earcups(&**hid, on, limit) {
                        let _ = dev.release(&mut stream, &cleanup());
                        return Err(e);
                    }
                }
            }
            Transport::Bragi(device) => {
                if !lock(&self.options).iter().any(|o| o.id == "lights" && o.value == OptionValue::Switch(true)) {
                    return Ok(());
                }
                if stream.job.is_none() {
                    stream.job = Some(device.acquire(limit)?);
                }
                if let Err(e) = bragi::frame(dev.model, device.wire(), frame, limit) {
                    let _ = dev.release(&mut stream, &cleanup());
                    return Err(e);
                }
            }
        }
        Ok(())
    }
    fn release(&self, limit: &Limit) -> DeviceResult<()> {
        let dev = self.target()?;
        let mut stream = dev.turn(limit)?;
        self.check(&dev)?;
        dev.release(&mut stream, limit)
    }
}
