// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{hs55dongle,hs80maxdongle,hs80maxV2dongle}/ matching .go files,
// backendListener and {hs55W,hs80maxW,hs80maxV2W} loadKeyAssignments, TriggerKeyAssignment.
// hs80rgb, headsetdongle, virtuosoWU, virtuosoSEWU, virtuosomaxdongle and voidelitedongle
// backendListener (GPL-3.0-or-later). VOID ELITE button and status bits from kodiakdirus'
// OpenLinkHub USB recordings, findings.md, VOID ELITE Wireless, receiver 0A55.
// XT report sources and button events from tothestars1/cueless docs/hardware-notes.md (MIT).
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

#[derive(Clone, Copy)]
pub(crate) enum Button {
    Wheel(u8),
    Equalizer,
}

impl Button {
    pub(crate) fn for_model(model: Model) -> Option<Self> {
        match model.series {
            Series::Hs55 => Some(Self::Wheel(2)),
            Series::Hs80Max => Some(Self::Wheel(1)),
            Series::Void if model.usb == 0x0a55 => Some(Self::Equalizer),
            _ => None,
        }
    }

    pub(crate) fn collection<'a>(self, main: &'a HidInfo, list: &'a [HidInfo]) -> Option<&'a HidInfo> {
        match self {
            Self::Wheel(_) => matching(main, list),
            // This receiver broadcasts button and status reports on the command collection.
            // Read a separate handle so the meter's discard_input never eats an edge.
            Self::Equalizer => list.iter().find(|info| *info == main && (5..=64).contains(&info.input_len)),
        }
    }

    fn down(self, report: &[u8]) -> Option<bool> {
        match (self, report) {
            (Self::Wheel(mask), [3, 1, 2, bits, ..]) if *bits == mask || *bits == 0 => Some(*bits == mask),
            (Self::Equalizer, [0x64, bits @ (0 | 1), level, 0xb1, 1..=5, ..]) if level & 0x7f <= 100 => Some(*bits == 1),
            // Mute, power, other collections and unknown combinations must not trigger assignments.
            _ => None,
        }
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

// Drain a bounded number of complete reports. An idle input collection is normal.
fn reports(hid: &dyn HidConnection, limit: &Limit, mut accept: impl FnMut(&[u8])) -> DeviceResult<()> {
    let mut buffer = [0; 64];
    let len = hid.info().input_len;
    let Some(report) = buffer.get_mut(..len) else { return Err(gone()) };
    let short = limit.at_most(Duration::from_millis(8));
    for _ in 0..12 {
        if short.remaining().is_zero() {
            break;
        }
        match hid.read(report, &short.at_most(Duration::from_millis(2))) {
            Err(e) if e.fault == Fault::Timeout => break,
            Err(e) => return Err(e),
            Ok(n) if n != len => continue,
            Ok(_) => accept(report),
        }
    }
    limit.check()
}

// USB HID Usage Tables, Consumer page 0x0C. Only these media controls can
// become activity sensors. In particular, E2 is an output mute control. It
// says nothing about the recording endpoint or the position of a microphone.
const MEDIA: [(u16, &str, &str); 8] = [
    (0xe9, "volume.up", "Volume up used"),
    (0xea, "volume.down", "Volume down used"),
    (0xe2, "playback.mute", "Playback mute button used"),
    (0xcd, "playback.toggle", "Play or pause used"),
    (0xb5, "playback.next", "Next track used"),
    (0xb6, "playback.previous", "Previous track used"),
    (0xb1, "playback.pause", "Pause used"),
    (0xb7, "playback.stop", "Stop used"),
];

#[derive(Default)]
pub(crate) struct MediaActivity {
    observed: [bool; MEDIA.len()],
}

impl MediaActivity {
    pub(crate) fn read(&mut self, hid: &dyn HidConnection, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let mut used = [false; MEDIA.len()];
        reports(hid, limit, |report| {
            // HS35 v3 has several collections on interface 0. The published
            // Consumer descriptor only defines report 06 (HeadsetControl #594).
            if hid.info().product_id == 0x2a13 && report.first() != Some(&6) {
                return;
            }
            let Some(usages) = hid.consumer_usages(report) else { return };
            for (active, (usage, _, _)) in used.iter_mut().zip(MEDIA) {
                *active |= usages.contains(&usage);
            }
        })?;
        let mut readings = vec![];
        for ((seen, active), (_, id, name)) in self.observed.iter_mut().zip(used).zip(MEDIA) {
            *seen |= active;
            if *seen {
                readings.push(flag(id, name, active));
            }
        }
        Ok(readings)
    }
}

// A button/boom notification is a momentary event, not the Windows recording mute state.
// Emit no value before the first valid report. Unavailable firmware stays distinguishable from idle.
pub(crate) fn microphone(hid: &dyn HidConnection, model: Model, observed: &AtomicBool, limit: &Limit) -> DeviceResult<Option<Measured>> {
    let mut used = false;
    reports(hid, limit, |report| {
        used |= match model.series {
            Series::Hs80Usb => matches!(report, [0x64, 2, _, ..] | [0x64, _, 0 | 0x80, ..]),
            Series::Void if model.usb == 0x0a55 => matches!(report, [0x64, 2, level, 0xb1, 1..=5, ..] if level & 0x7f <= 100),
            Series::Xt => matches!(report, [3, source, 2, 1, ..] if *source == u8::from(model.wireless())),
            Series::Virtuoso | Series::Se | Series::Max => matches!(report, [3, 0 | 1, 2, 1, ..]),
            _ => false,
        };
    })?;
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

pub(crate) struct ButtonListener {
    identity: DeviceIdentity,
    device: Arc<Headset>,
    generation: u64,
    button: Button,
    hid: Box<dyn HidConnection>,
    keys: [KeyInfo; 1],
    state: Mutex<Input>,
    closed: AtomicBool,
}

impl ButtonListener {
    pub(super) fn new(
        identity: DeviceIdentity,
        device: Arc<Headset>,
        generation: u64,
        button: Button,
        hid: Box<dyn HidConnection>,
    ) -> Self {
        let (id, name) = match button {
            Button::Wheel(_) => ("wheel.press", "Press volume wheel"),
            Button::Equalizer => ("eq.press", "Press EQ button"),
        };
        Self {
            identity,
            device,
            generation,
            button,
            hid,
            keys: [KeyInfo { id: id.into(), name: name.into(), usual: None, is_dial: false, place: None }],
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
            if std::mem::take(&mut state.down) && matches!(self.button, Button::Wheel(_)) {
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
            let Some(down) = self.button.down(report) else { continue };
            if down != state.down {
                state.down = down;
                // VOID reports button use in a status packet. There is no guaranteed
                // release packet, so send a single click and rearm on neutral status.
                if matches!(self.button, Button::Equalizer) {
                    if down {
                        return Ok(Some(KeyEvent { key: 0, change: KeyChange::Clicked }));
                    }
                    continue;
                }
                return Ok(event(down));
            }
        }
        Ok(None)
    }
}

impl Device for ButtonListener {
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
impl Drop for ButtonListener {
    fn drop(&mut self) {
        self.close();
    }
}
impl KeyDevice for ButtonListener {
    fn keys(&self) -> &[KeyInfo] {
        &self.keys
    }
    fn needs_hands(&self) -> bool {
        false
    }
    fn take_keys(&self, ids: &BTreeSet<String>, limit: &Limit) -> DeviceResult<()> {
        let mut state = self.turn(limit)?;
        if ids.iter().any(|id| id != &self.keys[0].id) {
            return Err(DeviceError::not_allowed("Choose a button this headset supports."));
        }
        self.hid.discard_input()?;
        let release = state.release || (state.down && matches!(self.button, Button::Wheel(_)));
        *state = Input { wanted: !ids.is_empty(), release, last: Some(Instant::now()), ..Input::default() };
        Ok(())
    }
    fn next_key(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        match self.next(limit) {
            Err(e) if e.fault == Fault::Timeout => Ok(None),
            result => result,
        }
    }
}
