// SPDX-License-Identifier: GPL-3.0-or-later
// OpenRGB (GPL-2.0-or-later), Controllers/CorsairPeripheralController/CorsairPeripheralController.cpp, ReadFirmwareInfo.
// OpenLinkHub (GPL-3.0-or-later), src/devices/k95/k95.go transfer and k70rgb/k70rgb.go UpdatePollingRate.
// DARK CORE SE feature reports from src/devices/darkcorergbseWU/darkcorergbseWU.go
// and darkcorergbsesongle/darkcorergbsesongle.go, getDeviceFirmware and getDeviceStatus.
use crate::{
    CORSAIR,
    keys::KeyState,
    lights,
    model::{Format, Layout, Model},
};
use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult, Fault},
    hid::{HidConnection, HidInfo},
    limit::Limit,
};
use std::{
    sync::{
        Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) struct Info {
    pub firmware: String,
    pub revision: u16,
    pub period: u8,
    pub iso: bool,
    pub layout: u8,
}

// OpenRGB ReadFirmwareInfo accepts the identification reply over input or feature.
// Settings and lighting still require a full output report.
pub(crate) fn control_reports(info: &HidInfo) -> bool {
    info.output_len == 65 && (info.input_len == 65 || info.input_len == 0 && info.feature_len == 65)
}

pub(crate) struct Link {
    pub model: Model,
    hid: Box<dyn HidConnection>,
    closed: AtomicBool,
    input_waiting: AtomicBool,
    state: Mutex<State>,
}

pub(crate) struct State {
    next: Instant,
    pub active: bool,
    pub response_written: bool,
    // Retain the original colours so changing brightness or its source can repaint a static effect.
    pub frame: Vec<Rgb>,
    pub keys: KeyState,
}
pub(crate) struct Session<'a> {
    link: &'a Link,
    pub state: MutexGuard<'a, State>,
}

pub(crate) fn cleanup() -> Limit {
    Limit::time_only(Duration::from_millis(300))
}
pub(crate) fn gone() -> DeviceError {
    DeviceError::lost("The device is no longer connected.")
}

fn wait_until(end: Instant, limit: &Limit) -> DeviceResult<()> {
    while Instant::now() < end {
        limit.check()?;
        thread::sleep(end.saturating_duration_since(Instant::now()).min(limit.remaining()).min(Duration::from_millis(2)));
    }
    limit.check()
}

impl Link {
    pub fn new(model: Model, hid: Box<dyn HidConnection>) -> Self {
        Self {
            model,
            hid,
            closed: AtomicBool::new(false),
            input_waiting: AtomicBool::new(false),
            state: Mutex::new(State {
                next: Instant::now(),
                active: false,
                response_written: false,
                frame: vec![],
                keys: KeyState::default(),
            }),
        }
    }
    fn lock(&self, limit: &Limit, priority: bool) -> DeviceResult<Session<'_>> {
        loop {
            limit.check()?;
            // A run of back-to-back frames must leave room for a sniper release or a handback.
            if !priority && self.input_waiting.load(Ordering::Acquire) {
                thread::sleep(limit.remaining().min(Duration::from_millis(1)));
                continue;
            }
            match self.state.try_lock() {
                Ok(state) => return Ok(Session { link: self, state }),
                Err(TryLockError::Poisoned(e)) => return Ok(Session { link: self, state: e.into_inner() }),
                Err(TryLockError::WouldBlock) => thread::sleep(limit.remaining().min(Duration::from_millis(1))),
            }
        }
    }
    pub fn session(&self, limit: &Limit) -> DeviceResult<Session<'_>> {
        let session = self.lock(limit, false)?;
        session.check(limit)?;
        Ok(session)
    }
    pub fn input_session(&self, limit: &Limit) -> DeviceResult<Session<'_>> {
        self.input_waiting.store(true, Ordering::Release);
        let result = self.lock(limit, true);
        self.input_waiting.store(false, Ordering::Release);
        let session = result?;
        session.check(limit)?;
        Ok(session)
    }
    pub fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let limit = cleanup();
        if let Ok(mut session) = self.lock(&limit, true) {
            let _ = session.release(&limit);
        }
        self.hid.close();
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.close();
    }
}

impl Session<'_> {
    pub fn connection(&self) -> &dyn HidConnection {
        &*self.link.hid
    }

    pub fn require_mouse(&self, limit: &Limit) -> DeviceResult<()> {
        if self.link.model.receiver() && crate::dark_core::query(self.connection(), 0x51, limit)?[0] != 2 {
            return Err(gone());
        }
        Ok(())
    }

    fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.link.closed.load(Ordering::Acquire) {
            return Err(gone());
        }
        limit.check()
    }

    pub fn send(&mut self, bytes: &[u8], limit: &Limit) -> DeviceResult<()> {
        wait_until(self.state.next, limit)?;
        if bytes != lights::HAND_BACK {
            self.check(limit)?;
        }
        let mut report = [0; 65];
        report[1..1 + bytes.len()].copy_from_slice(bytes);
        self.link.hid.write(&report, limit)?;
        let gap = if self.link.model.dark_core() { 10 } else { 2 };
        self.state.next = Instant::now() + Duration::from_millis(gap);
        Ok(())
    }

    // Passing. OpenRGB CorsairPeripheralController.cpp ReadFirmwareInfo (GPL-2.0-or-later).
    // Windows always includes the report id. Only the echoed read and matching USB ids authorise writes.
    pub fn info(&mut self, limit: &Limit) -> DeviceResult<Info> {
        let hid = &self.link.hid;
        let mut report = [0; 65];
        self.check(limit)?;
        if !self.link.model.dark_core() && hid.info().input_len == 65 {
            // A cold MK.2 may need a second query. Never retry a write or a mismatched identity.
            let mut cold = self.link.model.format == Format::Full(Layout::Mk2);
            loop {
                self.check(limit)?;
                hid.discard_input()?;
                self.send(&[0x0e, 1], limit)?;
                self.check(limit)?;
                match hid.read(&mut report, &limit.at_most(Duration::from_secs(1))) {
                    Ok(65) if cold && report == [0; 65] => cold = false,
                    Ok(65) => return self.parse(&report),
                    Ok(_) => return Err(DeviceError::bad_reply("The device sent an incomplete identification report.")),
                    Err(e) if cold && e.fault == Fault::Timeout => cold = false,
                    Err(e) if e.fault == Fault::Timeout && hid.info().feature_len == 65 => break,
                    Err(e) => return Err(e),
                }
            }
        }
        report.fill(0);
        report[..3].copy_from_slice(&[0, 0x0e, 1]);
        self.check(limit)?;
        hid.set_feature(&report, limit)?;
        report.fill(0);
        self.check(limit)?;
        hid.get_feature(&mut report, limit)?;
        self.parse(&report)
    }

    fn parse(&self, report: &[u8; 65]) -> DeviceResult<Info> {
        let m = self.link.model;
        let data = &report[1..];
        // The keyboard branch of OpenRGB swaps the product bytes. NXP identifiers are little endian.
        if report[..3] != [0, 0x0e, 1]
            || data[12..14] != CORSAIR.to_le_bytes()
            || data[14..16] != m.pid.to_le_bytes()
            || data[20] != m.class()
            || matches!(&data[8..10], [0, 0] | [255, 255])
        {
            return Err(DeviceError::bad_reply("The identification report does not match this device."));
        }
        if matches!(m.format, Format::Full(_) | Format::Limited(_) | Format::Red(_)) && data[23] > 4 {
            return Err(DeviceError::bad_reply("The keyboard did not report a known layout."));
        }
        Ok(Info {
            firmware: format!("{}.{}", data[9], data[8]),
            revision: u16::from_le_bytes([data[8], data[9]]),
            period: data[16],
            iso: matches!(data[23], 1 | 2),
            layout: data[23],
        })
    }

    pub fn show(&mut self, slots: &[u8], frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        let model = self.link.model;
        if !self.state.active {
            self.state.active = true;
            lights::start(model, &mut |p| self.send(p, limit))?;
        }
        lights::show(model, slots, frame, &mut |p| self.send(p, limit))
    }

    pub fn release(&mut self, limit: &Limit) -> DeviceResult<()> {
        if self.state.active {
            self.send(lights::HAND_BACK, limit)?;
            self.state.active = false;
        }
        Ok(())
    }

    pub fn polling(&mut self, bytes: &[u8], limit: &Limit) -> DeviceResult<()> {
        // OLH k70rgb/k70rgb.go UpdatePollingRate stops lighting first. The USB device may reconnect.
        self.release(limit)?;
        wait_until(Instant::now() + Duration::from_millis(40), limit)?;
        self.send(bytes, limit)
    }
}
