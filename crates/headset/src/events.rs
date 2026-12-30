// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{hs55dongle,hs80maxdongle,hs80maxV2dongle}/ matching .go files,
// backendListener and {hs55W,hs80maxW,hs80maxV2W} loadKeyAssignments, TriggerKeyAssignment.
// hs80rgb, headsetdongle, virtuosoWU, virtuosoSEWU backendListener (GPL-3.0-or-later).
// Passive only. We never write to the event collection, claim the volume wheel,
// enter software mode to elicit events or translate a microphone press to speaker mute.
use crate::{Headset, Model, Series, flag, gone};
use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Fault, Measured},
    hid::{HidConnection, HidInfo},
    key::{KeyChange, KeyDevice, KeyEvent, KeyInfo},
    limit::Limit,
    state::DeviceKind,
};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) fn mask(model: Model) -> Option<u8> {
    match model.series {
        Series::Hs55 => Some(2),
        Series::Hs80Max => Some(1),
        _ => None,
    }
}

pub(crate) fn matching<'a>(main: &HidInfo, list: &'a [HidInfo]) -> Option<&'a HidInfo> {
    let serial = main.serial.as_deref()?.trim();
    if serial.is_empty() || serial.len() > 64 || main.input_len != 64 || main.output_len != 64 {
        return None;
    }
    let same = |info: &&HidInfo| {
        info.vendor_id == main.vendor_id
            && info.product_id == main.product_id
            && info.interface == main.interface
            && info.usage_page == 0xff42
            && info.serial.as_deref().map(str::trim) == Some(serial)
    };
    // Never borrow events from another receiver with the same serial.
    if list.iter().filter(same).filter(|i| i.usage == 1).count() != 1 {
        return None;
    }
    let mut candidates = list
        .iter()
        .filter(same)
        .filter(|i| i.usage == 2 && (4..=64).contains(&i.input_len) && i.output_len == 0 && !i.path.eq_ignore_ascii_case(&main.path));
    let candidate = candidates.next()?;
    candidates.next().is_none().then_some(candidate)
}

// A button/boom notification is a momentary event, not the Windows recording mute state.
// Emit no value before the first valid report. Unavailable firmware stays distinguishable from idle.
pub(crate) fn microphone(hid: &dyn HidConnection, hs80: bool, observed: &AtomicBool, limit: &Limit) -> DeviceResult<Option<Measured>> {
    let mut buffer = [0; 64];
    let len = hid.info().input_len;
    let Some(report) = buffer.get_mut(..len) else { return Ok(None) };
    let short = limit.at_most(Duration::from_millis(8));
    let mut used = false;
    for _ in 0..12 {
        if short.remaining().is_zero() {
            break;
        }
        match hid.read(report, &short.at_most(Duration::from_millis(2))) {
            Err(e) if e.fault == Fault::Timeout => break,
            Err(e) => return Err(e),
            Ok(n) if n != len => continue,
            Ok(_) => {}
        }
        used |= if hs80 { matches!(report, [0x64, 2, _, ..] | [0x64, _, 0 | 0x80, ..]) } else { matches!(report, [3, 0 | 1, 2, 1, ..]) };
    }
    limit.check()?;
    if used {
        observed.store(true, Ordering::Relaxed);
    }
    Ok(observed.load(Ordering::Relaxed).then(|| flag("mic.control", "Microphone control used", used)))
}

#[derive(Default)]
struct Input {
    wanted: bool,
    down: bool,
    release: bool,
    last: Option<Instant>,
}

pub(crate) struct Scroll {
    identity: DeviceIdentity,
    device: Arc<Headset>,
    generation: u64,
    mask: u8,
    hid: Box<dyn HidConnection>,
    keys: [KeyInfo; 1],
    state: Mutex<Input>,
    closed: AtomicBool,
}

impl Scroll {
    pub(super) fn new(identity: DeviceIdentity, device: Arc<Headset>, generation: u64, mask: u8, hid: Box<dyn HidConnection>) -> Self {
        Self {
            identity,
            device,
            generation,
            mask,
            hid,
            keys: [KeyInfo { id: "wheel.press".into(), name: "Press volume wheel".into(), usual: None, is_dial: false, place: None }],
            state: Mutex::default(),
            closed: AtomicBool::new(false),
        }
    }
    fn check(&self) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire)
            || self.device.closed.load(Ordering::Acquire)
            || self.device.generation.load(Ordering::Acquire) != self.generation
        {
            return Err(gone());
        }
        Ok(())
    }
    fn turn(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, Input>> {
        loop {
            self.check()?;
            limit.check()?;
            match self.state.try_lock() {
                Ok(g) => return Ok(g),
                Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1).min(limit.remaining())),
            }
        }
    }
    fn next(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        let event = |down| Some(KeyEvent { key: 0, change: if down { KeyChange::Down } else { KeyChange::Up } });
        let mut state = self.turn(limit)?;
        if std::mem::take(&mut state.release) {
            return Ok(event(false));
        }
        if !state.wanted {
            drop(state);
            thread::sleep(limit.remaining().min(Duration::from_millis(50)));
            self.check()?;
            return Ok(None);
        }
        if state.last.is_some_and(|last| last.elapsed() >= Duration::from_secs(2)) {
            self.hid.discard_input()?;
            state.last = Some(Instant::now());
            if std::mem::take(&mut state.down) {
                return Ok(event(false));
            }
        }
        state.last = Some(Instant::now());
        let mut data = [0; 64];
        let len = self.hid.info().input_len;
        let Some(report) = data.get_mut(..len) else { return Err(gone()) };
        for _ in 0..32 {
            limit.check()?;
            let n = self.hid.read(report, &limit.at_most(Duration::from_millis(100)))?;
            self.check()?;
            if n != len {
                continue;
            }
            let &[3, 1, 2, bits, ..] = &*report else { continue };
            // Only one control is documented on each of these receivers. Never turn
            // unknown combinations or an all-ones error reply into a press.
            if bits != 0 && bits != self.mask {
                continue;
            }
            let down = bits == self.mask;
            if down != state.down {
                state.down = down;
                return Ok(event(down));
            }
        }
        Ok(None)
    }
}

impl Device for Scroll {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::Headset)
    }
    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.hid.close();
            self.device.keys_open.store(false, Ordering::Release);
        }
    }
}
impl Drop for Scroll {
    fn drop(&mut self) {
        self.close();
    }
}
impl KeyDevice for Scroll {
    fn keys(&self) -> &[KeyInfo] {
        &self.keys
    }
    fn needs_hands(&self) -> bool {
        false
    }
    fn take_keys(&self, ids: &BTreeSet<String>, limit: &Limit) -> DeviceResult<()> {
        let mut state = self.turn(limit)?;
        if ids.iter().any(|id| id != &self.keys[0].id) {
            return Err(DeviceError::not_allowed("Only the headset wheel press can be assigned."));
        }
        self.hid.discard_input()?;
        *state = Input { wanted: !ids.is_empty(), release: state.release || state.down, last: Some(Instant::now()), ..Input::default() };
        Ok(())
    }
    fn next_key(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        match self.next(limit) {
            Err(e) if e.fault == Fault::Timeout => Ok(None),
            result => result,
        }
    }
}
