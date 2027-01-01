// SPDX-License-Identifier: GPL-3.0-or-later
//! Older Corsair peripherals. The lighting or settings job shares a connection with the key job.
//! There is no known firmware timeout after a crash.
#![forbid(unsafe_code)]

mod bindings;
mod dark_core;
mod keys;
mod layout;
mod lights;
mod model;
mod options;
#[cfg(test)]
mod tests;
mod wire;

use keys::Controls;
use layout::Map;
use model::{Block, Format, MODELS, Model, SETTINGS};
use nocue_core::{
    color::Rgb,
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, LedZone, LightingDevice},
    hid::{HidInfo, HidSystem},
    key::KeyDevice,
    limit::Limit,
    option::{DeviceOption, OptionValue, Options},
    state::DeviceKind,
};
use std::{
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Deref,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use wire::{Link, Session, cleanup, gone};

const CORSAIR: u16 = 0x1b1c;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn bounded<'a, T>(mutex: &'a Mutex<T>, limit: &Limit) -> DeviceResult<MutexGuard<'a, T>> {
    loop {
        limit.check()?;
        match mutex.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
            Err(TryLockError::WouldBlock) => thread::sleep(limit.remaining().min(Duration::from_millis(1))),
        }
    }
}

/// Register the same family (or a clone) for lights, meters and keys.
#[derive(Clone)]
pub struct LegacyFamily {
    hid: Arc<dyn HidSystem>,
    devices: Arc<Mutex<BTreeMap<String, Weak<Peripheral>>>>,
    #[cfg(test)]
    simulate_blocked: bool,
}

struct Entry {
    found: Found,
    info: HidInfo,
    model: Model,
    input: Option<HidInfo>,
}

fn key(info: &HidInfo) -> String {
    info.serial
        .as_deref()
        .map(str::trim)
        .filter(|s| (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_graphic() && !matches!(c, b'/' | b'\\' | b'@')))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{:04X}", info.product_id))
}

// OLH backendListener uses interface 0. Never open the keyboard, mouse or consumer collection.
fn companion(all: &[HidInfo], info: &HidInfo, model: Model) -> Option<HidInfo> {
    info.serial.as_deref().filter(|s| !s.trim().is_empty())?;
    let same = |d: &&HidInfo| d.vendor_id == CORSAIR && d.product_id == info.product_id && d.serial == info.serial;
    let min = if model.class() == 0xc0 {
        21
    } else if model.dark_core() {
        8
    } else {
        5
    };
    let mut candidates = all
        .iter()
        .filter(same)
        .filter(|d| d.interface == Some(0) && d.usage_page >= 0xff00 && d.path != info.path && (min..=65).contains(&d.input_len));
    let first = candidates.next()?;
    if candidates.any(|d| d.path != first.path)
        || all.iter().filter(same).any(|d| d.interface == Some(1) && d.usage_page == 0xffc2 && d.path != info.path)
    {
        return None;
    }
    Some(first.clone())
}

impl LegacyFamily {
    pub fn new(hid: Arc<dyn HidSystem>) -> Self {
        Self {
            hid,
            devices: Arc::default(),
            #[cfg(test)]
            simulate_blocked: false,
        }
    }

    fn scan(&self, keys: bool) -> DeviceResult<Vec<Entry>> {
        let all = self.hid.enumerate(CORSAIR)?;
        let mut entries = BTreeMap::new();
        for info in &all {
            let Some(&model) = MODELS.iter().find(|m| m.pid == info.product_id) else { continue };
            if info.vendor_id != CORSAIR
                || info.usage_page != 0xffc2
                || !(info.interface == Some(model.interface()) || model.class() == 0xc2 && info.interface.is_none())
            {
                continue;
            }
            let input = match model.block {
                Block::Ready => None,
                #[cfg(test)]
                _ if self.simulate_blocked => None,
                Block::OptionalKeyboard(_) => companion(&all, info, model),
                Block::KeyboardControls(_) | Block::MouseButtons => {
                    let Some(d) = companion(&all, info, model) else { continue };
                    Some(d)
                }
            };
            entries.insert(info.path.clone(), (model, info, input));
        }
        let mut result = vec![];
        for (model, info, input) in entries.values() {
            let mut id = key(info);
            if entries.values().filter(|(_, d, _)| key(d) == id).count() > 1 {
                let mut hash = DefaultHasher::new();
                info.path.hash(&mut hash);
                id.push_str(&format!("@{:016x}", hash.finish()));
            }
            let found = Found { id: format!("legacy:{id}"), name: model.name.into(), parent: None, is_tested: false };
            result.push(Entry { found, info: (*info).clone(), model: *model, input: input.clone() });
        }
        if keys {
            result.extend(dark_core::meters(&all).into_iter().filter_map(|(found, info)| dark_core::managed(&all, &found, &info)));
            result.retain(|e| e.input.is_some());
        }
        Ok(result)
    }

    fn open_job(&self, id: &str, options: &Options, limit: &Limit, keys: bool) -> DeviceResult<Option<Arc<Handle>>> {
        limit.check()?;
        let Some(entry) = self.scan(keys)?.into_iter().find(|e| e.found.id == id) else { return Ok(None) };
        self.acquire(entry, options, limit, keys)
    }

    fn acquire(&self, entry: Entry, options: &Options, limit: &Limit, keys: bool) -> DeviceResult<Option<Arc<Handle>>> {
        let id = &entry.found.id;
        let path = entry.info.path.clone();
        let mut devices = bounded(&self.devices, limit)?;
        devices.retain(|_, dev| dev.strong_count() != 0);
        if let Some(dev) = devices.get(&path).and_then(Weak::upgrade) {
            let mut roles = bounded(&dev.roles, limit)?;
            if roles.iter().any(|r| *r) && dev.check_input().is_ok() {
                if &dev.identity.id != id
                    || dev.link.model.pid != entry.model.pid
                    || dev.controls.as_ref().is_some_and(|c| Some(c.path()) != entry.input.as_ref().map(|i| i.path.as_str()))
                {
                    return Err(gone());
                }
                if keys && dev.controls.is_none() {
                    return Ok(None);
                }
                if roles[usize::from(keys)] {
                    return Err(DeviceError::not_allowed("This part of the device is already in use."));
                }
                roles[usize::from(keys)] = true;
                drop(roles);
                return Ok(Some(Arc::new(Handle { dev, keys, closed: AtomicBool::new(false) })));
            }
        }
        let dev = self.connect(entry, options, limit)?;
        if keys && dev.controls.is_none() {
            dev.shutdown();
            return Ok(None);
        }
        lock(&dev.roles)[usize::from(keys)] = true;
        devices.insert(path, Arc::downgrade(&dev));
        Ok(Some(Arc::new(Handle { dev, keys, closed: AtomicBool::new(false) })))
    }

    fn connect(&self, entry: Entry, options: &Options, limit: &Limit) -> DeviceResult<Arc<Peripheral>> {
        let Entry { found, info, model, input } = entry;
        if !wire::control_reports(&info) {
            return Err(DeviceError::bad_reply("Unexpected report size for this device."));
        }
        limit.check()?;
        let connection = self.hid.open(&info)?;
        if connection.info() != &info {
            connection.close();
            return Err(gone());
        }
        let link = Link::new(model, connection);
        let mut session = link.session(limit)?;
        let status = session.info(limit)?;
        let map = Map::new(model, status.iso);
        let mut settings = options::available(model, status.period);
        if model.format == Format::Unlit && settings.is_empty() {
            return Err(DeviceError::bad_reply("Unknown keyboard polling rate."));
        }
        let listen = |input: HidInfo| {
            limit.check()?;
            let listener = self.hid.open(&input)?;
            if listener.info() != &input {
                listener.close();
                return Err(gone());
            }
            Controls::new(listener, model, &status, &map, limit)
        };
        let controls = match input.map(listen).transpose() {
            // These boards already support lights alone. A missing map or an inaccessible
            // input collection must not revoke that capability or trigger any key writes.
            Err(_) if matches!(model.block, Block::OptionalKeyboard(_)) => {
                limit.check()?;
                None
            }
            // A denied input collection still permits battery queries. Do not restore
            // any mouse settings in this case, even if software DPI was enabled.
            Err(_) if model.dark_core() => {
                limit.check()?;
                settings.clear();
                None
            }
            result => result?,
        };
        if let Some(c) = &controls {
            options::controls(model, &mut settings, &c.bindings);
        }
        let commands = options::restore(model, &mut settings, options)?;
        // The listener must be running before the mouse can leave its own DPI settings.
        if controls.is_none() {
            for bytes in commands {
                session.send(&bytes, limit)?;
            }
        }
        limit.check()?;
        drop(session);
        let identity = DeviceIdentity { id: found.id, name: found.name, firmware: Some(status.firmware), is_tested: false };
        let dev = Arc::new(Peripheral { identity, map, link, settings: Mutex::new(settings), roles: Mutex::default(), controls });
        if let Some(c) = &dev.controls {
            limit.check()?;
            c.listen(Arc::downgrade(&dev))?;
        }
        Ok(dev)
    }
}

impl Family<dyn LightingDevice> for LegacyFamily {
    fn products(&self) -> Vec<u16> {
        MODELS.iter().map(|m| m.pid).collect()
    }
    fn name(&self) -> &str {
        "Corsair NXP"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(self.scan(false)?.into_iter().map(|e| e.found).collect())
    }
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        Ok(self.open_job(id, options, limit, false)?.map(|d| d as Arc<dyn LightingDevice>))
    }
}

impl Family<dyn KeyDevice> for LegacyFamily {
    fn products(&self) -> Vec<u16> {
        MODELS.iter().chain(SETTINGS).filter(|m| m.has_controls()).map(|m| m.pid).collect()
    }
    fn name(&self) -> &str {
        "Corsair NXP"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(self.scan(true)?.into_iter().map(|e| e.found).collect())
    }
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn KeyDevice>>> {
        Ok(self.open_job(id, options, limit, true)?.map(|d| d as Arc<dyn KeyDevice>))
    }
}

struct Peripheral {
    identity: DeviceIdentity,
    map: Map,
    link: Link,
    settings: Mutex<Vec<DeviceOption>>,
    roles: Mutex<[bool; 2]>,
    controls: Option<Controls>,
}

struct Handle {
    dev: Arc<Peripheral>,
    keys: bool,
    closed: AtomicBool,
}

impl Deref for Handle {
    type Target = Peripheral;
    fn deref(&self) -> &Peripheral {
        &self.dev
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.close();
    }
}
impl Handle {
    fn session(&self, limit: &Limit) -> DeviceResult<Session<'_>> {
        let session = self.link.session(limit)?;
        if self.closed.load(Ordering::Acquire) {
            return Err(gone());
        }
        self.check_input()?;
        Ok(session)
    }
}

impl Device for Handle {
    fn kind(&self) -> Option<DeviceKind> {
        Some(match self.link.model.format {
            Format::Mat | Format::Stand => DeviceKind::Accessory,
            Format::Mouse(_) => DeviceKind::Mouse,
            _ => DeviceKind::Keyboard,
        })
    }
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut roles = lock(&self.roles);
        roles[usize::from(self.keys)] = false;
        if !roles.iter().any(|r| *r) {
            self.shutdown();
        } else if let Ok(mut s) = self.link.session(&cleanup()) {
            if self.keys {
                s.state.keys.forget();
                if let Some(c) = &self.controls {
                    c.forget();
                }
            }
            if self.give_back(&mut s, &cleanup()).is_err() {
                drop(s);
                self.shutdown();
            }
        } else {
            self.shutdown();
        }
    }
    fn options(&self) -> Vec<DeviceOption> {
        if self.keys { vec![] } else { lock(&self.settings).clone() }
    }
    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let mut session = self.session(limit)?;
        let mut settings = self.options();
        let item = settings.iter_mut().find(|item| item.id == id && item.kind.fits(value)).ok_or_else(options::invalid)?;
        if item.value == *value {
            return Ok(());
        }
        item.value = value.clone();
        let item = item.clone();
        if let Err(e) = self.change(&mut session, &settings, &item, limit) {
            let _ = self.give_back(&mut session, &cleanup());
            return Err(e);
        }
        *lock(&self.settings) = settings;
        Ok(())
    }
}

impl LightingDevice for Handle {
    fn zones(&self) -> &[LedZone] {
        &self.map.zones
    }
    fn led_count(&self) -> usize {
        self.map.slots.len()
    }
    fn max_fps(&self) -> u32 {
        match self.link.model.format {
            Format::Full(_) | Format::Red(_) => 20,
            _ => 30,
        }
    }
    fn show(&self, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        let mut session = self.session(limit)?;
        if frame.len() != self.led_count() {
            return Err(DeviceError::not_allowed("The number of colours does not match the lights."));
        }
        if let Err(e) = self.frame(&mut session, frame, limit) {
            let _ = self.give_back(&mut session, &cleanup());
            return Err(e);
        }
        Ok(())
    }
    fn release(&self, limit: &Limit) -> DeviceResult<()> {
        self.give_back(&mut self.session(limit)?, limit)
    }
}
