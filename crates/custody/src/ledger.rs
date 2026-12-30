// SPDX-License-Identifier: GPL-3.0-or-later
//! What this process knows about every cooler it has ever seen. Nobody holds the lock while talking to a device.
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use nocue_core::hid::HidInfo;

/// How long an observation counts while others keep everybody waiting. They have to be silent for as long as `patience` in that time.
fn holds_for(patience: Duration) -> Duration {
    patience + patience / 3 + Duration::from_secs(1)
}

/// How long it counts that nobody talked to a cooler. If it could not be handed back, less listening is enough the next time.
const DESERTED: Duration = Duration::from_secs(10);

/// A cooler that is there right now. The key stays the same for as long as the process lives, whatever happens to the path.
#[derive(Clone, Debug)]
pub(crate) struct Cooler {
    pub key: usize,
    pub info: HidInfo,
    /// What the rest of noCUE calls it, and what the user's settings go by.
    pub id: String,
}

struct Known {
    info: HidInfo,
    id: String,
    /// Since when no look has found it.
    gone: Option<Instant>,
    /// How many open handles of this process control it.
    seats: u32,
    /// This process has put it in software mode, and it has not confirmed since that it looks after itself.
    is_owed: bool,
    /// Grows whenever somebody may have put it in software mode.
    touched: u64,
    /// What `touched` was when it last confirmed onboard mode.
    confirmed: Option<u64>,
    /// When it confirmed that, or somebody else was heard to control it. `None` as soon as anything has happened since.
    settled: Option<Instant>,
    /// When this process last sent it anything.
    spoke: Option<Instant>,
    /// When it turned out that nobody talks to it, although somebody may have put it in software mode.
    deserted: Option<Instant>,
    /// The last attempt to hand it back has failed.
    has_failed: bool,
}

impl Known {
    fn is_safe(&self) -> bool {
        self.confirmed == Some(self.touched)
    }

    fn cooler(&self, key: usize) -> Cooler {
        Cooler { key, info: self.info.clone(), id: self.id.clone() }
    }

    fn touch(&mut self) {
        self.touched += 1;
        self.settled = None;
        self.deserted = None;
    }
}

// A key can still be held by a seat, a listener, or an in-flight rescue.
// Never recycle it. If identity churn exhausts the book, continue serving
// known coolers and decline to take over new ones for this process lifetime.
pub(crate) const MAX_IDENTITIES: usize = 512;

#[derive(Default)]
struct Book {
    known: Vec<Known>,
    /// A previous process may have taken these before a reset hid them from the first scan.
    unseen: BTreeSet<String>,
    incomplete: bool,
}

#[derive(Default)]
pub(crate) struct Ledger(Mutex<Book>);

impl Ledger {
    fn open(&self) -> MutexGuard<'_, Book> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, key: usize, change: impl FnOnce(&mut Known)) {
        if let Some(known) = self.open().known.get_mut(key) {
            change(known);
        }
    }

    /// Takes down what a look has found. `name` makes an id of the serial number, or of whatever there is without one. Two that would have the
    /// same are numbered in the order in which they came.
    pub fn update(&self, found: Vec<HidInfo>, name: impl Fn(&HidInfo) -> String) -> (Vec<Cooler>, bool) {
        let Book { known, incomplete, unseen } = &mut *self.open();
        *incomplete = false;
        // The same place, unless it says itself that it is another one.
        let is_same = |a: &HidInfo, b: &HidInfo| a.path == b.path && (a.serial == b.serial || a.serial.is_none() || b.serial.is_none());
        let mut keys: Vec<_> = found.iter().map(|info| known.iter().position(|k| is_same(&k.info, info))).collect();
        for (at, info) in found.iter().enumerate() {
            if keys[at].is_none() && info.serial.is_some() {
                // One with the same serial number has moved to another port.
                let is_same = |known: &HidInfo| known.product_id == info.product_id && known.serial == info.serial;
                keys[at] = known.iter().enumerate().position(|(i, k)| is_same(&k.info) && !keys.contains(&Some(i)));
            }
        }
        for (i, k) in known.iter_mut().enumerate() {
            k.gone = if keys.contains(&Some(i)) { None } else { k.gone.or_else(|| Some(Instant::now())) };
        }
        let mut coolers = Vec::with_capacity(found.len());
        for (key, info) in keys.into_iter().zip(found) {
            if key.is_none() && known.len() >= MAX_IDENTITIES {
                *incomplete = true;
                continue;
            }
            let key = key.unwrap_or(known.len());
            let is_named = known.get(key).is_some_and(|k| k.info.serial.is_some() || info.serial.is_none());
            // One that could not be examined this time still has the serial number from before.
            let serial = info.serial.clone().or_else(|| known.get(key).and_then(|k| k.info.serial.clone()));
            let whole = HidInfo { serial, ..info.clone() };
            if !is_named {
                let first = name(&whole);
                let is_free = |id: &str| known.iter().enumerate().all(|(i, k)| i == key || k.id != id);
                let id =
                    (1..).map(|n| if n == 1 { first.clone() } else { format!("{first}#{n}") }).find(|id| is_free(id)).unwrap_or_default();
                match known.get_mut(key) {
                    Some(k) => k.id = id,
                    None => known.push(Known {
                        info: info.clone(),
                        id,
                        gone: None,
                        seats: 0,
                        is_owed: false,
                        touched: 0,
                        confirmed: None,
                        settled: None,
                        spoke: None,
                        deserted: None,
                        has_failed: false,
                    }),
                }
            }
            if let Some(k) = known.get_mut(key) {
                if unseen.remove(&k.id) {
                    k.is_owed = true;
                    k.touch();
                }
                k.info = whole;
                coolers.push(Cooler { key, info, id: k.id.clone() });
            }
        }
        (coolers, *incomplete)
    }

    pub fn incomplete(&self) -> bool {
        self.open().incomplete
    }

    pub fn recover(&self, pending: &BTreeSet<String>, family: &str) {
        let belongs = |id: &&String| id.split_once(':').is_some_and(|(prefix, _)| prefix == family);
        self.open().unseen.extend(pending.iter().filter(belongs).cloned());
    }

    pub fn unseen(&self, id: Option<&str>) -> bool {
        let book = self.open();
        id.map_or_else(|| !book.unseen.is_empty(), |id| book.unseen.contains(id))
    }

    /// Those that may be in software mode, by where they were last seen.
    pub fn unsafe_ones(&self) -> Vec<Cooler> {
        let book = self.open();
        book.known.iter().enumerate().filter(|(_, k)| !k.is_safe()).map(|(key, k)| k.cooler(key)).collect()
    }

    /// Whether one is gone that may be in software mode. One that this process controls counts only if `ours`: otherwise the one who does
    /// that will notice. `matters` is asked about each.
    pub fn is_one_lost(&self, ours: bool, matters: impl Fn(&Cooler) -> bool) -> bool {
        let lost: Vec<_> = {
            let book = self.open();
            let lost = |k: &Known| k.gone.is_some() && !k.is_safe() && (ours || k.seats == 0);
            book.known.iter().enumerate().filter(|(_, k)| lost(k)).map(|(key, k)| k.cooler(key)).collect()
        };
        lost.iter().any(matters)
    }

    pub fn is_owed(&self, key: usize) -> bool {
        self.open().known.get(key).is_some_and(|k| k.is_owed)
    }

    /// Whether the last look has found the one with this id.
    pub fn is_there(&self, id: &str) -> bool {
        self.open().known.iter().any(|k| k.id == id && k.gone.is_none())
    }

    /// How many it has ever seen.
    pub fn count(&self) -> usize {
        self.open().known.len()
    }

    /// Whether the last thing that is known about it is that it was in onboard mode.
    pub fn is_safe(&self, key: usize) -> bool {
        self.open().known.get(key).is_some_and(Known::is_safe)
    }

    pub fn is_ours(&self, key: usize) -> bool {
        self.open().known.get(key).is_some_and(|k| k.seats > 0)
    }

    /// Somebody else controls it, so it is in software mode.
    pub fn heard(&self, key: usize) {
        self.change(key, |k| {
            k.touch();
            k.settled = Some(Instant::now());
        });
    }

    /// Nobody has talked to it for long enough.
    pub fn desert(&self, key: usize) {
        self.change(key, |k| k.deserted = Some(Instant::now()));
    }

    pub fn is_deserted(&self, key: usize) -> bool {
        self.open().known.get(key).is_some_and(|k| k.deserted.is_some_and(|at| at.elapsed() < DESERTED))
    }

    /// Whether the last attempt to hand it back has failed.
    pub fn has_failed(&self, key: usize) -> bool {
        self.open().known.get(key).is_some_and(|k| k.has_failed)
    }

    pub fn set_failed(&self, key: usize, has_failed: bool) {
        self.change(key, |k| k.has_failed = has_failed);
    }

    /// Anybody may have put any of them in software mode.
    pub fn touch_all(&self) {
        self.open().known.iter_mut().for_each(Known::touch);
    }

    /// Whether it has confirmed onboard mode, or somebody was heard to control it, after that moment. That does not hold for ever: others may
    /// keep everybody waiting for a long time.
    pub fn is_settled_since(&self, key: usize, since: Instant, patience: Duration) -> bool {
        let is_fresh = |at: Instant| at >= since && at.elapsed() < holds_for(patience);
        self.open().known.get(key).is_some_and(|k| k.settled.is_some_and(is_fresh))
    }

    pub fn was_heard_since(&self, key: usize, since: Instant) -> bool {
        self.open().known.get(key).is_some_and(|k| !k.is_safe() && k.settled.is_some_and(|at| at >= since))
    }

    /// Ask for this before a cooler is asked to confirm onboard mode, and give it back with the confirmation. Whatever happens in between
    /// makes it worthless.
    pub fn stamp(&self, key: usize) -> u64 {
        self.open().known.get(key).map_or(0, |k| k.touched)
    }

    pub fn confirm(&self, key: usize, stamp: u64) {
        self.change(key, |k| {
            k.confirmed = Some(stamp);
            k.deserted = None;
            if k.is_safe() {
                k.settled = Some(Instant::now());
                k.is_owed = false;
            }
        });
    }

    pub fn speak(&self, key: usize) {
        self.change(key, |k| k.spoke = Some(Instant::now()));
    }

    /// Whether anything that was heard after that moment could have been this process itself.
    pub fn has_spoken_since(&self, key: usize, since: Instant) -> bool {
        self.open().known.get(key).is_some_and(|k| k.spoke.is_some_and(|at| at >= since))
    }

    pub fn seat(self: &Arc<Self>, key: usize) -> Seat {
        Seat(Arc::new(Place { ledger: self.clone(), key, taken: AtomicBool::new(false) }))
    }
}

/// Taken by whoever controls this cooler, from before the first command until the last one. An open handle alone controls nothing. All clones
/// are one seat, and it is left at the latest when the last of them is gone.
#[derive(Clone)]
pub struct Seat(Arc<Place>);

struct Place {
    ledger: Arc<Ledger>,
    key: usize,
    taken: AtomicBool,
}

impl Seat {
    /// Right before a command after which noCUE decides how fast it runs.
    pub fn take(&self) {
        let Place { ledger, key, taken } = &*self.0;
        let is_new = !taken.swap(true, Ordering::AcqRel);
        ledger.change(*key, |k| {
            k.seats += u32::from(is_new);
            k.is_owed = true;
            k.touch();
        });
    }

    /// Right before the last command, whatever comes of it, and before closing the connection. From then on others may look after it.
    pub fn leave(&self) {
        self.0.leave();
    }

    /// Ask for this before the cooler is asked to confirm that it runs well by itself, and give it back with the confirmation. Whatever happens
    /// in between makes it worthless.
    pub fn stamp(&self) -> u64 {
        self.0.ledger.stamp(self.0.key)
    }

    pub fn confirm(&self, stamp: u64) {
        self.0.ledger.confirm(self.0.key, stamp);
    }
}

impl Place {
    fn leave(&self) {
        if self.taken.swap(false, Ordering::AcqRel) {
            self.ledger.change(self.key, |k| k.seats = k.seats.saturating_sub(1));
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.leave();
    }
}
