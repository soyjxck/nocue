// SPDX-License-Identifier: GPL-3.0-or-later
// Input format, tap and swipe thresholds, and calibration from OpenLinkHub
// src/devices/nexus/nexus.go, backendListener, screenGesture.update, touchX and
// database/nexus/nexus.json media-control (GPL-3.0-or-later).
// Only read touch reports. The active user's app performs the assigned actions.
use super::{
    NAME, NexusFamily, PRODUCT, Registration,
    layout::{EDGES, Page},
};
use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Fault, Found, Place},
    hid::HidConnection,
    key::{KeyChange, KeyDevice, KeyEvent, KeyInfo, Press},
    limit::Limit,
    option::Options,
    state::DeviceKind,
};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MEDIA: [(&str, Press); 6] = [
    ("Volume down", Press::VolumeDown),
    ("Volume up", Press::VolumeUp),
    ("Play or pause", Press::PlayPause),
    ("Stop", Press::StopMedia),
    ("Previous track", Press::PreviousTrack),
    ("Next track", Press::NextTrack),
];

fn keys() -> Vec<KeyInfo> {
    let mut out = Vec::new();
    for (i, right) in EDGES.iter().copied().enumerate() {
        let x = if i == 0 { 0 } else { EDGES[i - 1] };
        out.push(KeyInfo {
            id: format!("tile{}", i + 1),
            name: format!("Tile {} on status pages", i + 1),
            usual: None,
            is_dial: false,
            place: Some(Place { x: x as u16, y: 0, width: (right - x) as u16, height: 48 }),
        });
    }
    for (i, (name, usual)) in MEDIA.into_iter().enumerate() {
        out.push(KeyInfo {
            id: format!("media{}", i + 1),
            name: format!("Media · {name}"),
            usual: Some(usual),
            is_dial: false,
            place: None,
        });
    }
    out
}

impl Registration {
    fn can_listen(&self) -> bool {
        // Use a second handle on the verified display collection. A keyboard or mouse
        // collection with the same VID/PID must never become an input source here.
        self.present.load(Ordering::Acquire)
            && (8..=512).contains(&self.info.input_len)
            && !matches!((self.info.usage_page, self.info.usage), (1, 2 | 6 | 7) | (7, _))
    }
}

impl Family<dyn KeyDevice> for NexusFamily {
    fn name(&self) -> &str {
        "iCUE NEXUS touch"
    }
    fn products(&self) -> Vec<u16> {
        vec![PRODUCT]
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        let live = self.paths.lock().unwrap_or_else(PoisonError::into_inner);
        let mut strips: Vec<_> = live
            .values()
            .filter(|r| r.can_listen())
            .map(|r| Found { id: r.identity.id.clone(), name: NAME.into(), parent: None, is_tested: false })
            .collect();
        strips.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(strips)
    }
    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn KeyDevice>>> {
        limit.check()?;
        let Some(strip) =
            self.paths.lock().unwrap_or_else(PoisonError::into_inner).values().find(|r| r.identity.id == id && r.can_listen()).cloned()
        else {
            return Ok(None);
        };
        let hid = self.hid.open(&strip.info)?;
        if hid.info() != &strip.info || !strip.can_listen() {
            hid.close();
            return Err(DeviceError::lost("The NEXUS touch connection changed."));
        }
        if let Err(e) = limit.check() {
            hid.close();
            return Err(e);
        }
        if strip.listener.swap(true, Ordering::AcqRel) {
            hid.close();
            return Err(DeviceError::not_allowed("The NEXUS touch listener is already open."));
        }
        Ok(Some(Arc::new(Touch { strip, hid, keys: keys(), closed: AtomicBool::new(false), state: Mutex::default() })))
    }
}

#[derive(Default)]
struct Gesture {
    start: Option<u16>,
    moved: bool,
    swipe: Option<bool>,
}
enum Action {
    Tap(u16),
    Swipe(bool),
}
impl Gesture {
    fn accept(&mut self, data: &[u8]) -> Option<Action> {
        let &[1, 2, 0x21, _, _, state, lo, hi, ..] = data else {
            *self = Self::default();
            return None;
        };
        let x = u16::from_le_bytes([lo, hi]);
        if x > 640 || state > 1 {
            *self = Self::default();
            return None;
        }
        if state == 1 {
            let start = *self.start.get_or_insert(x);
            let distance = i32::from(x) - i32::from(start);
            self.moved |= distance.abs() > 20;
            if distance.abs() >= 80 {
                self.swipe.get_or_insert(distance < 0);
            }
            return None;
        }
        let contact = std::mem::take(self);
        let start = contact.start?;
        if let Some(forward) = contact.swipe {
            Some(Action::Swipe(forward))
        } else if !contact.moved {
            Some(Action::Tap(start))
        } else {
            None
        }
    }
}

fn index(x: u16, page: &Page) -> Option<usize> {
    if page.selected == "media" {
        // The media page has gaps between keys.
        let bounds = [(0, 72), (82, 175), (185, 285), (295, 395), (405, 505), (515, 640)];
        return bounds.iter().position(|&(lo, hi)| (lo..=hi).contains(&x)).map(|i| i + 6);
    }
    // Interpolate the raw touch coordinate between calibrated media midpoints.
    // The rightmost valid report, 640, belongs to the final screen pixel.
    let (mut raw, mut pixel) = (0, 0);
    for (end, right) in [77, 180, 290, 400, 510, 640].into_iter().zip(EDGES) {
        if usize::from(x) <= end {
            let at = pixel + (usize::from(x) - raw) * (right - pixel) / (end - raw);
            let (index, cell) = page.cells().enumerate().find(|(_, c)| at.min(639) < c.right)?;
            return (cell.kind != "blank").then_some(index);
        }
        (raw, pixel) = (end, right);
    }
    None
}

#[derive(Default)]
struct Input {
    gesture: Gesture,
    wanted: BTreeSet<String>,
    revision: Option<u64>,
    last: Option<Instant>,
}

struct Touch {
    strip: Arc<Registration>,
    hid: Box<dyn HidConnection>,
    keys: Vec<KeyInfo>,
    closed: AtomicBool,
    state: Mutex<Input>,
}

impl Touch {
    fn check(&self) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) || !self.strip.can_listen() {
            return Err(DeviceError::lost("The NEXUS touch listener was closed."));
        }
        Ok(())
    }

    fn turn(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, Input>> {
        loop {
            self.check()?;
            limit.check()?;
            match self.state.try_lock() {
                Ok(input) => return Ok(input),
                Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1).min(limit.remaining())),
            }
        }
    }

    fn listen(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        let mut data = [0; 512];
        loop {
            let mut input = self.turn(limit)?;
            let (armed, revision) = {
                let view = self.strip.view();
                (view.armed(), view.revision)
            };
            if !armed {
                input.revision = None;
                input.gesture = Gesture::default();
                drop(input);
                thread::sleep(Duration::from_millis(25).min(limit.remaining()));
                continue;
            }
            // Do not replay contacts from other pages, users or a previous listening lease.
            if input.revision != Some(revision) || input.last.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
                input.gesture = Gesture::default();
                self.hid.discard_input()?;
                input.revision = Some(revision);
            }
            input.last = Some(Instant::now());
            let size = self.strip.info.input_len;
            let n = match self.hid.read(&mut data[..size], &limit.at_most(Duration::from_millis(100))) {
                Ok(n) => n,
                Err(e) if e.fault == Fault::Timeout => continue,
                Err(e) => return Err(e),
            };
            self.check()?;
            limit.check()?;
            let mut view = self.strip.view();
            if !view.armed() || view.revision != revision || n != size {
                input.gesture = Gesture::default();
                continue;
            }
            match input.gesture.accept(&data[..size]) {
                Some(Action::Swipe(forward)) => {
                    view.swipe(forward);
                    return Ok(None);
                }
                Some(Action::Tap(x)) => {
                    let Some(key) = index(x, &view.page) else { continue };
                    // A page code cannot invoke a key assignment, even when a tile at
                    // this position on a built-in page was assigned to a macro.
                    if view.page.is_saved() {
                        let tapped = view.page.cells().nth(key).map(|c| c.kind.to_owned());
                        if let Some(kind) = tapped {
                            view.navigate(&kind);
                        }
                        return Ok(None);
                    }
                    if self.keys.get(key).is_some_and(|k| k.usual.is_some() || input.wanted.contains(&k.id)) {
                        return Ok(Some(KeyEvent { key, change: KeyChange::Clicked }));
                    }
                }
                None => {}
            }
        }
    }
}

impl Device for Touch {
    fn identity(&self) -> &DeviceIdentity {
        &self.strip.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::Accessory)
    }
    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.hid.close();
            self.strip.listener.store(false, Ordering::Release);
        }
    }
}
impl Drop for Touch {
    fn drop(&mut self) {
        self.close();
    }
}

impl KeyDevice for Touch {
    fn keys(&self) -> &[KeyInfo] {
        &self.keys
    }
    fn needs_hands(&self) -> bool {
        false
    }
    fn take_keys(&self, ids: &BTreeSet<String>, limit: &Limit) -> DeviceResult<()> {
        let mut input = self.turn(limit)?;
        if ids.iter().any(|id| !self.keys.iter().any(|key| &key.id == id)) {
            return Err(DeviceError::not_allowed("Only the listed NEXUS tiles can be assigned."));
        }
        *input = Input { wanted: ids.clone(), ..Input::default() };
        Ok(())
    }
    fn next_key(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        match self.listen(limit) {
            Err(e) if e.fault == Fault::Timeout => Ok(None),
            result => result,
        }
    }
}
