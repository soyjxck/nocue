// SPDX-License-Identifier: GPL-3.0-or-later
//! Exclusive handoff to a browser. This driver never chooses an image or enters a bootloader.
//! The serial number identifies the device. Reserve its entire product ID, since the device may
//! reappear with a different path or no serial while the browser owns it.
use std::{
    sync::{Arc, Mutex, Weak},
    thread,
    time::{Duration, Instant},
};

use nocue_bragi::{Wire, Wrapping};
use nocue_core::{
    device::{DeviceError, DeviceMode, DeviceResult},
    firmware::{FirmwareControl, FirmwareState, FirmwareStore, FirmwareTarget, kind, model, version},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
};

use crate::{BRAGI, CORSAIR, EVENTS, PeripheralFamily, QUESTIONS, Unit, lock, lock_within, own_mutex, sensible};

const BUSY: &str = "Another firmware check is in progress. Please wait.";
const CHANGED: &str = "Connect the same wired device directly, with no other device of this model, and try again.";
const NOT_READY: &str = "The device did not confirm its normal mode and firmware. Keep it paused until the updater is finished.";
const PENDING: &str = "A firmware pause is still in effect. Finish or cancel the browser update before resuming.";
const ACCESS: &str = "noCUE could not release every connection. Leave the browser updater closed and try resuming.";
const TIME: Duration = Duration::from_secs(3);
const WAIT: &str = "Only clear a permanently removed device. Wait for the updater to finish and a minute of successful scans.";
const MISSING: Duration = Duration::from_secs(60);
const MAX_GAP: Duration = Duration::from_secs(10);

pub(super) struct Gate {
    hid: Arc<dyn HidSystem>,
    store: Arc<dyn FirmwareStore>,
    /// Only pause and resume use this. Neither the publish loop nor USB waits for disk.
    change: Mutex<()>,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    disabled: bool,
    // None while a retry is in flight or the reservation is already known.
    retry: Option<Instant>,
    paused: Option<FirmwareTarget>,
    problem: Option<String>,
    /// First and latest successful observations, reset on uncertainty or a long gap.
    absent: Option<(Instant, Instant)>,
    eligible: Vec<HidInfo>,
    ports: Vec<Port>,
}

/// Count even a handle still being opened, a listener, or in-flight I/O that outlives close().
struct Port {
    info: HidInfo,
    live: Weak<()>,
    target: Option<FirmwareTarget>,
}

impl State {
    fn loaded(&mut self, record: Result<Option<FirmwareTarget>, String>) {
        match record {
            Ok(target) if target.as_ref().is_none_or(FirmwareTarget::valid) => {
                self.disabled = false;
                self.retry = None;
                self.paused = target;
                self.problem = self.paused.as_ref().map(|_| PENDING.into());
            }
            _ => {
                self.disabled = true;
                self.retry = Some(Instant::now() + Duration::from_secs(5));
                self.problem = Some("Cannot read the saved firmware pause. noCUE will try again.".into());
            }
        }
    }

    fn active(&self, pid: u16) -> bool {
        self.ports.iter().any(|p| p.info.product_id == pid && p.live.strong_count() > 0)
    }

    /// An update can temporarily hide the runtime PID. Clearing is a separate, explicit
    /// recovery action for a permanently removed device, never a timeout-based resume.
    fn observe(&mut self, all: &[HidInfo], now: Instant) {
        let Some(target) = &self.paused else { return };
        let serial = target.id.split_once(':').map(|(_, serial)| serial);
        if self.active(target.pid)
            || all.iter().filter(|p| p.vendor_id == CORSAIR).any(|p| {
                p.product_id == target.pid
                || p.product_id == 0x0C0C // LIGHTING NODE boot loader
                || nocue_known::product(p.product_id).is_none()
                || p.usage_page == 0
                || (p.input_len == 0 && p.output_len == 0 && p.feature_len == 0)
                || p.serial.as_deref().zip(serial).is_some_and(|(a,b)| a.eq_ignore_ascii_case(b))
            })
        {
            self.absent = None;
            return;
        }
        let since = self.absent.filter(|(_, last)| now.saturating_duration_since(*last) <= MAX_GAP).map_or(now, |(start, _)| start);
        self.absent = Some((since, now));
    }

    fn removable(&self, now: Instant) -> bool {
        self.paused.as_ref().is_some_and(|target| !self.active(target.pid))
            && self.absent.is_some_and(|(since, last)| {
                last.saturating_duration_since(since) >= MISSING && now.saturating_duration_since(last) <= MAX_GAP
            })
    }

    fn blocks(&self, pid: u16) -> bool {
        model(pid).is_some() && (self.disabled || self.paused.as_ref().is_some_and(|t| t.pid == pid))
    }

    fn snapshot(&self) -> FirmwareState {
        let mut state = FirmwareState {
            paused: self.paused.clone(),
            problem: self.problem.clone(),
            can_clear: self.removable(Instant::now()),
            ..Default::default()
        };
        if !self.disabled && state.paused.is_none() {
            for port in &self.ports {
                if port.live.strong_count() > 0
                    && let Some(target) = &port.target
                    && self.eligible.contains(&port.info)
                    && !state.targets.contains(target)
                {
                    state.targets.push(target.clone());
                }
            }
            state.targets.sort_by_key(|t| t.pid);
        }
        state
    }
}

// Resume can only ask for mode and version. Never start a login or negotiate a session
// with a device whose firmware may just have changed.
fn readback_format(pid: u16, width: usize) -> Option<Wrapping> {
    model(pid)?;
    match (pid, crate::by_product(pid)?.speech) {
        (0x2B0D | 0x2B0E, crate::Speech::Session { number: 0, has_login: false }) if width == 1025 => {
            Some(Wrapping::Session { target: 0, session: 0 })
        }
        (0x2B0D | 0x2B0E, _) => None,
        (_, crate::Speech::First) => Some(Wrapping::V1(0)),
        _ => None,
    }
}

/// Only a single, known wired command collection is eligible. Do not coalesce duplicate paths
/// the way ordinary discovery can. Any ambiguous or inaccessible identity is a reason to wait.
fn eligible(all: &[HidInfo], pid: u16) -> Option<(&HidInfo, &HidInfo)> {
    let name = model(pid)?;
    let device = crate::by_product(pid)?;
    if device.name != name || device.kind() != kind(pid)? || device.has_battery || device.is_nameless || device.waits_for.is_some() {
        return None;
    }
    let ports = || all.iter().filter(|p| p.vendor_id == CORSAIR && p.product_id == pid);
    let mut commands = ports().filter(|p| p.usage_page == BRAGI && p.usage == QUESTIONS);
    let info = commands.next()?;
    readback_format(pid, info.input_len)?;
    let serial = sensible(info.serial.as_deref())?;
    if commands.next().is_some()
        || info.interface != Some(1)
        || info.input_len != info.output_len
        || !(info.input_len == 65 || device.keyboard().is_some() && matches!(info.input_len, 129 | 257 | 513 | 1025))
        || info.serial.as_ref() != Some(&serial)
        // A second device may expose only part of its composite interface during a reset.
        || ports().any(|p| {
            p.path.is_empty()
                || p.path.chars().any(char::is_control)
                || p.usage_page == 0
                || (p.input_len == 0 && p.output_len == 0 && p.feature_len == 0)
                || p.serial != info.serial
        })
        || all.iter().any(|p| {
            p.vendor_id == CORSAIR && p.product_id != pid && p.serial.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&serial))
        })
    {
        return None;
    }
    let mut events = ports().filter(|p| p.usage_page == BRAGI && p.usage == EVENTS);
    let event = events.next()?;
    (events.next().is_none() && !event.path.eq_ignore_ascii_case(&info.path) && (23..=1025).contains(&event.input_len))
        .then_some((info, event))
}

impl PeripheralFamily {
    #[cfg(test)]
    pub(crate) fn observe_absence(&self, scans: impl Iterator<Item = Instant>) {
        let mut state = lock(&self.firmware.as_ref().unwrap().state);
        for at in scans {
            state.observe(&[], at);
        }
    }

    #[cfg(test)]
    pub(crate) fn retry_firmware_now(&self) {
        let mut state = lock(&self.firmware.as_ref().unwrap().state);
        if state.retry.is_some() {
            state.retry = Some(Instant::now());
        }
    }

    pub fn with_firmware_store(hid: Arc<dyn HidSystem>, store: Arc<dyn FirmwareStore>) -> Self {
        let mut state = State::default();
        state.loaded(store.load());
        let gate = Arc::new(Gate { hid, store, change: Mutex::new(()), state: Arc::new(Mutex::new(state)) });
        let mut family = Self::new(gate.clone());
        family.firmware = Some(gate);
        family
    }

    fn gate(&self, target: &FirmwareTarget) -> Result<&Gate, String> {
        self.firmware.as_deref().filter(|_| target.valid()).ok_or_else(|| CHANGED.into())
    }

    fn drain(&self, gate: &Gate, pid: u16, limit: &Limit) -> Result<(), String> {
        loop {
            if limit.check().is_err() {
                return Err(ACCESS.into());
            }
            for unit in self.units.all() {
                if unit.cable_info().is_some_and(|i| i.product_id == pid) {
                    // Returns held buttons and onboard control, terminates the ear, closes the
                    // command wire and invalidates old shares even if the host retains them.
                    unit.end();
                }
            }
            if !lock(&gate.state).active(pid) {
                return Ok(());
            }
            // An opener may still hold the place, or cancellation may still be under way.
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn read_back(&self, gate: &Gate, target: &FirmwareTarget) -> Result<String, String> {
        let limit = Limit::time_only(TIME);
        self.drain(gate, target.pid, &limit)?;
        let (info, events) = gate.fresh(target)?;
        let format = readback_format(target.pid, info.input_len).ok_or(CHANGED)?;
        // The change lock and persistent reservation exclude all ordinary opens. This single
        // inspection deliberately bypasses Unit::open, login, lights and restoring saved options.
        let hid = gate.hid.open_verified(&info).map_err(|_| CHANGED)?;
        let wire = Wire::new(hid, format, own_mutex()).map_err(|_| NOT_READY)?;
        let read = || -> DeviceResult<String> {
            if wire.call(&limit).mode()? != DeviceMode::Onboard {
                return Err(DeviceError::not_allowed(NOT_READY));
            }
            let value = crate::version(wire.call(&limit).firmware()?);
            if wire.call(&limit).mode()? != DeviceMode::Onboard || version(&value).is_none() {
                return Err(DeviceError::not_allowed(NOT_READY));
            }
            Ok(value)
        };
        let result = read();
        wire.close();
        let value = result.map_err(|_| NOT_READY)?;
        // Check persistence on both handoff and recovery. Do the final USB check
        // after disk I/O so a slow read cannot hide a reset.
        gate.confirm_saved(target)?;
        // A reset or a second device arriving during the read invalidates the evidence.
        // A new path between attempts is fine, but both collections must survive this one.
        if gate.fresh(target)? != (info, events) {
            return Err(CHANGED.into());
        }
        Ok(value)
    }
}

impl FirmwareControl for PeripheralFamily {
    fn status(&self) -> FirmwareState {
        self.firmware.as_ref().map(|g| lock(&g.state).snapshot()).unwrap_or_default()
    }

    fn pause(&self, target: &FirmwareTarget) -> Result<(), String> {
        let gate = self.gate(target)?;
        let _change = gate.change.try_lock().map_err(|_| BUSY)?;
        if !self.status().targets.contains(target) {
            return Err(CHANGED.into());
        }
        let (info, _) = gate.fresh(target)?;
        let place = self.units.of(&target.id);
        let limit = Limit::time_only(TIME);
        let held = lock_within(&place, &limit).map_err(|_| BUSY)?;
        let unit = held.upgrade().filter(|u| u.cable_info() == Some(&info)).ok_or(CHANGED)?;
        if !unit.confirm_firmware(&target.version, &limit).unwrap_or(false) {
            return Err(CHANGED.into());
        }
        drop(held);
        // Even when the disk is slow or unavailable, leave the device in normal service
        // until there is a durable marker. Any racing open must first register a permit.
        gate.store.save(target)?;
        {
            let mut state = lock(&gate.state);
            state.paused = Some(target.clone());
            state.problem = Some(PENDING.into());
        }
        // The browser is offered only on this call's positive acknowledgement. A failed drain,
        // missing reply or changed version leaves the durable reservation for explicit recovery.
        let version = self.read_back(gate, target).inspect_err(|reason| {
            lock(&gate.state).problem = Some(reason.clone());
        })?;
        if version != target.version {
            let reason = "Firmware changed during handoff. Leave the updater closed and verify the device before resuming.";
            lock(&gate.state).problem = Some(reason.into());
            return Err(reason.into());
        }
        lock(&gate.state).problem = None;
        Ok(())
    }

    fn resume(&self, target: &FirmwareTarget) -> Result<String, String> {
        let gate = self.gate(target)?;
        let _change = gate.change.try_lock().map_err(|_| BUSY)?;
        {
            let mut state = lock(&gate.state);
            if state.paused.as_ref() != Some(target) {
                return Err(CHANGED.into());
            }
            state.problem = Some(PENDING.into());
        }
        // Keep the reason visible after the request's short-lived notification disappears.
        let found = self.read_back(gate, target).inspect_err(|reason| {
            lock(&gate.state).problem = Some(reason.clone());
        })?;
        if version(&found) < version(&target.version) {
            let reason = "The device reports older firmware. Leave it paused and check with Corsair support.";
            lock(&gate.state).problem = Some(reason.into());
            return Err(reason.into());
        }
        gate.finish(target)?;
        Ok(found)
    }

    fn clear(&self, target: &FirmwareTarget) -> Result<(), String> {
        let gate = self.gate(target)?;
        let _change = gate.change.try_lock().map_err(|_| BUSY)?;
        {
            let state = lock(&gate.state);
            if state.paused.as_ref() != Some(target) || !state.removable(Instant::now()) {
                return Err(WAIT.into());
            }
        }
        // No active probe or firmware read. A cached HID listing cannot authorize clearing.
        gate.confirm_saved(target)?;
        gate.inspect()?;
        if !lock(&gate.state).removable(Instant::now()) {
            return Err(WAIT.into());
        }
        gate.finish(target)
    }
}

impl Gate {
    fn retry_load(&self) {
        {
            let mut state = lock(&self.state);
            if state.retry.is_none_or(|when| Instant::now() < when) {
                return;
            }
            state.retry = None;
        }
        // No pause or resume is eligible while disabled. Keep every pilot blocked
        // until a complete, valid read, without holding up USB enumeration.
        let state = self.state.clone();
        let store = self.store.clone();
        if thread::Builder::new()
            .name("firmware pause".into())
            .spawn(move || {
                let record = store.load();
                lock(&state).loaded(record);
            })
            .is_err()
        {
            lock(&self.state).retry = Some(Instant::now() + Duration::from_secs(5));
        }
    }

    fn confirm_saved(&self, target: &FirmwareTarget) -> Result<(), String> {
        if matches!(self.store.load(), Ok(Some(saved)) if saved == *target) {
            return Ok(());
        }
        let reason = "Cannot confirm the saved pause. Keep the updater closed and check the pause after restarting noCUE.";
        lock(&self.state).problem = Some(reason.into());
        Err(reason.into())
    }

    fn finish(&self, target: &FirmwareTarget) -> Result<(), String> {
        self.store.clear_if(target).inspect_err(|_| {
            lock(&self.state).problem = Some("Could not remove the saved pause. Keep the updater closed and try again.".into());
        })?;
        let mut state = lock(&self.state);
        state.paused = None;
        state.problem = None;
        state.absent = None;
        Ok(())
    }

    fn record_scan(&self, scan: DeviceResult<Vec<HidInfo>>) -> DeviceResult<Vec<HidInfo>> {
        let all = scan.inspect_err(|_| {
            let mut state = lock(&self.state);
            state.absent = None;
            state.eligible.clear();
        })?;
        let eligible = all
            .iter()
            .filter(|p| p.vendor_id == CORSAIR && p.usage_page == BRAGI && p.usage == QUESTIONS)
            .filter(|p| eligible(&all, p.product_id).is_some_and(|(command, _)| command == *p))
            .cloned()
            .collect();
        let mut state = lock(&self.state);
        state.observe(&all, Instant::now());
        state.eligible = eligible;
        Ok(all)
    }

    fn inspect(&self) -> Result<Vec<HidInfo>, String> {
        self.record_scan(self.hid.enumerate_fresh(CORSAIR)).map_err(|_| "Could not refresh USB devices. Check Devices again.".into())
    }

    fn fresh(&self, target: &FirmwareTarget) -> Result<(HidInfo, HidInfo), String> {
        let all = self.inspect()?;
        let matches = all.iter().filter(|p| p.vendor_id == CORSAIR && p.product_id == target.pid);
        if matches.clone().next().is_none() {
            return Err("Still waiting for the original device. Let the updater finish before reconnecting it by USB.".into());
        }
        if matches.filter(|p| p.usage_page == BRAGI && p.usage == QUESTIONS).count() > 1 {
            return Err("More than one matching interface. Once the updater has closed, connect only the original device.".into());
        }
        let (info, events) =
            eligible(&all, target.pid).ok_or("Cannot verify the USB interfaces. Wait for the updater to finish and check the cable.")?;
        if info.serial.as_deref() != target.id.split_once(':').map(|(_, serial)| serial) {
            return Err("A different device of this model is connected. Use the original device after the updater closes.".into());
        }
        Ok((info.clone(), events.clone()))
    }

    pub(super) fn remember(&self, unit: &Unit) -> DeviceResult<()> {
        let Some(info) = unit.cable_info().filter(|i| model(i.product_id).is_some()) else { return Ok(()) };
        let mut state = lock(&self.state);
        if state.blocks(info.product_id) {
            return Err(DeviceError::lost(PENDING));
        }
        if let Some(version) = &unit.identity.firmware
            && let Some(port) = state.ports.iter_mut().rev().find(|p| p.info == *info && p.live.strong_count() > 0)
        {
            let target = FirmwareTarget { pid: info.product_id, id: unit.id.clone(), version: version.clone() };
            if target.valid()
                && Some(unit.model.kind()) == kind(target.pid)
                && info.serial.as_deref() == target.id.split_once(':').map(|(_, serial)| serial)
            {
                port.target = Some(target);
            }
        }
        Ok(())
    }
}

impl HidSystem for Gate {
    fn enumerate(&self, vendor_id: u16) -> DeviceResult<Vec<HidInfo>> {
        if vendor_id != CORSAIR {
            return self.hid.enumerate(vendor_id);
        }
        self.retry_load();
        let mut all = self.record_scan(self.hid.enumerate(vendor_id))?;
        let state = lock(&self.state);
        all.retain(|info| !state.blocks(info.product_id));
        Ok(all)
    }

    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        if model(info.product_id).is_none() {
            return self.hid.open(info);
        }
        let permit = Arc::new(());
        {
            let mut state = lock(&self.state);
            if state.blocks(info.product_id) {
                return Err(DeviceError::lost(PENDING));
            }
            state.ports.retain(|p| p.live.strong_count() > 0);
            state.ports.push(Port { info: info.clone(), live: Arc::downgrade(&permit), target: None });
        }
        let hid = if sensible(info.serial.as_deref()).is_some() { self.hid.open_verified(info)? } else { self.hid.open(info)? };
        if lock(&self.state).blocks(info.product_id) {
            hid.close();
            return Err(DeviceError::lost(PENDING));
        }
        let handle = Arc::new(Handle { hid, _permit: permit });
        Ok(Box::new(Tracked { info: info.clone(), open: Mutex::new(Some(handle)) }))
    }
}

// Native close cancels outstanding transfers but can return before their handles are released.
// Keep one permit until the last such transfer returns and the underlying handle is gone.
struct Handle {
    hid: Box<dyn HidConnection>,
    _permit: Arc<()>,
}

struct Tracked {
    info: HidInfo,
    open: Mutex<Option<Arc<Handle>>>,
}

impl Tracked {
    fn handle(&self) -> DeviceResult<Arc<Handle>> {
        lock(&self.open).clone().ok_or_else(|| DeviceError::lost("The device has been released."))
    }
}

impl HidConnection for Tracked {
    fn info(&self) -> &HidInfo {
        &self.info
    }
    fn usb_version(&self) -> Option<u16> {
        self.handle().ok()?.hid.usb_version()
    }
    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.handle()?.hid.write(report, limit)
    }
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        self.handle()?.hid.read(report, limit)
    }
    fn set_feature(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.handle()?.hid.set_feature(report, limit)
    }
    fn get_feature(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<()> {
        self.handle()?.hid.get_feature(report, limit)
    }
    fn discard_input(&self) -> DeviceResult<()> {
        self.handle()?.hid.discard_input()
    }
    fn close(&self) {
        let handle = lock(&self.open).take();
        if let Some(handle) = handle {
            handle.hid.close();
        }
    }
}
