// SPDX-License-Identifier: GPL-3.0-or-later
// OpenRGB Controllers/CorsairLightingNodeController/CorsairLightingNodeController.cpp (SetChannelLEDs,
// SendDirect, SendPortState, SendCommit), Adam Honse, GPL-2.0-or-later.
// OpenLinkHub src/devices/{lnpro,cpro,lncore}/*.go (writeColor), Nikola Jurkovic, GPL-3.0-or-later.
use std::{
    sync::{
        Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError, TryLockResult,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use nocue_core::{
    color::Rgb,
    device::{Device, DeviceError, DeviceIdentity, DeviceMode, DeviceResult, Duties, LedZone, LightingDevice},
    limit::Limit,
    option::{DeviceOption, OptionValue},
};

use crate::{layout::Layout, protocol::Wire, settings::Control};

const CHUNK: usize = 50;

pub(super) struct Node {
    pub wire: Wire,
    identity: DeviceIdentity,
    layout: Layout,
    pub control: Option<Control>,
    state: RwLock<State>,
    waiting: AtomicUsize,
    frame: Mutex<()>,
}

pub(super) struct State {
    pub mode: Option<DeviceMode>,
    // What was confirmed at the last orderly stop. The user may already have changed the
    // preference for the next one by the time we check the actual PWM outputs again.
    pub handed_back: Duties,
    generation: u64,
    active: [AtomicBool; 2],
}

impl State {
    pub fn switch(&mut self, mode: Option<DeviceMode>) {
        self.generation = self.generation.wrapping_add(1);
        self.mode = mode;
    }
}

impl Node {
    pub fn new(wire: Wire, identity: DeviceIdentity, layout: Layout, control: Option<Control>) -> Self {
        let state = State { mode: Some(DeviceMode::Software), handed_back: Duties::new(), generation: 0, active: Default::default() };
        Self { wire, identity, layout, control, state: RwLock::new(state), waiting: AtomicUsize::new(0), frame: Mutex::new(()) }
    }

    pub fn control(&self) -> DeviceResult<&Control> {
        self.control.as_ref().ok_or_else(|| DeviceError::not_allowed("This controller has no fan ports."))
    }

    pub fn cooling(&self, limit: &Limit) -> DeviceResult<RwLockWriteGuard<'_, State>> {
        self.acquire(limit, || self.state.try_write())
    }

    pub fn sampling(&self, limit: &Limit) -> DeviceResult<RwLockReadGuard<'_, State>> {
        self.acquire(limit, || self.state.try_read())
    }

    fn acquire<T>(&self, limit: &Limit, attempt: impl Fn() -> TryLockResult<T>) -> DeviceResult<T> {
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Release);
            }
        }
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let _waiting = Waiting(&self.waiting);
        loop {
            self.wire.check(limit)?;
            match attempt() {
                Ok(state) => return Ok(state),
                Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1).min(limit.remaining())),
            }
        }
    }

    pub fn release_ports(&self, state: &mut State, limit: &Limit) -> DeviceResult<()> {
        state.generation = state.generation.wrapping_add(1);
        let mut result = Ok(());
        for (port, active) in state.active.iter_mut().enumerate() {
            let active = active.get_mut();
            if !*active {
                continue;
            }
            // Select the existing hardware effect. Don't send the reset, effect or save sequence
            // used by OpenLinkHub on exit. Hardware effects persist across power cycles.
            match self.wire.light(&[0x38, port as u8, 1], limit) {
                Ok(true) => *active = false,
                Ok(false) => result = Err(DeviceError::timeout("The lighting controller is busy.")),
                Err(e) if e.is_lost() => return Err(e),
                Err(e) => result = Err(e),
            }
        }
        result
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.close();
    }
}

impl Device for Node {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    fn close(&self) {
        if let Some(control) = &self.control {
            control.seat.leave();
        }
        self.wire.close();
    }

    fn options(&self) -> Vec<DeviceOption> {
        let mut options = self.layout.options.clone();
        if let Some(control) = &self.control {
            control.options(&mut options);
        }
        options
    }

    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        self.wire.check(limit)?;
        self.control()?.change(id, value)
    }
}

impl LightingDevice for Node {
    fn zones(&self) -> &[LedZone] {
        &self.layout.zones
    }
    fn led_count(&self) -> usize {
        self.layout.count
    }
    fn max_fps(&self) -> u32 {
        30
    }

    fn show(&self, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        self.wire.check(limit)?;
        if frame.len() != self.led_count() {
            return Err(DeviceError::not_allowed(format!("Expected {} colours.", self.led_count())));
        }
        let _frame = match self.frame.try_lock() {
            Ok(frame) => frame,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return Ok(()),
        };
        let mut generation = None;
        let mut send = |command: &[u8], start: Option<usize>| -> DeviceResult<bool> {
            self.wire.check(limit)?;
            if self.waiting.load(Ordering::Acquire) != 0 {
                return Ok(false);
            }
            // Never hold the local or Windows lock across two packets. A fan update can drop a frame.
            let state = match self.state.try_read() {
                Ok(state) => state,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => return Ok(false),
            };
            if state.mode != Some(DeviceMode::Software) || *generation.get_or_insert(state.generation) != state.generation {
                return Ok(false);
            }
            let sent = self.wire.light(command, limit);
            if !matches!(sent, Ok(false))
                && let Some(port) = start
            {
                // A missing ACK may mean the port changed mode. A dropped frame that
                // never got the Windows mutex cannot require a handback.
                state.active[port].store(true, Ordering::Relaxed);
            }
            sent
        };

        let mut remaining = frame;
        for (port, &count) in self.layout.ports.iter().enumerate() {
            if count == 0 {
                continue;
            }
            let (colours, tail) =
                remaining.split_at_checked(count).ok_or_else(|| DeviceError::not_allowed("Incomplete lighting frame."))?;
            remaining = tail;
            if !send(&[0x38, port as u8, 2], Some(port))? {
                return Ok(());
            }
            // As in SetChannelLEDs, send three planes per chunk and the true size of the final
            // chunk. No count, brightness, protocol or persistent LED configuration changes.
            for (part, chunk) in colours.chunks(CHUNK).enumerate() {
                for plane in 0..3 {
                    let mut packet = [0; CHUNK + 5];
                    packet[..5].copy_from_slice(&[0x32, port as u8, (part * CHUNK) as u8, chunk.len() as u8, plane]);
                    for (out, colour) in packet[5..].iter_mut().zip(chunk) {
                        *out = match plane {
                            0 => colour.r,
                            1 => colour.g,
                            _ => colour.b,
                        };
                    }
                    if !send(&packet, None)? {
                        return Ok(());
                    }
                }
            }
            if !send(&[0x33, 0xff], None)? {
                return Ok(());
            }
        }
        Ok(())
    }

    fn release(&self, limit: &Limit) -> DeviceResult<()> {
        let mut state = self.cooling(limit)?;
        self.release_ports(&mut state, limit)
    }
}
