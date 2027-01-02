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

/// A slash denotes a part, '@' a port and '#' an old enumeration suffix.
/// Replacing separators could borrow the permissions of another real serial.
/// Numbers filled with the same character are common placeholders.
pub(crate) fn serial(info: &HidInfo) -> Option<&str> {
    info.serial.as_deref().filter(|s| {
        let mut chars = s.chars();
        let first = chars.next();
        !s.trim().is_empty()
            && !s.contains(['/', '\\', '@', '#'])
            && !s.chars().any(char::is_control)
            && (chars.clone().next().is_none() || chars.any(|c| Some(c) != first))
    })
}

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
    pub shared: bool,
}

struct Known {
    info: HidInfo,
    id: String,
    /// Once more than one cooler has this number, a port is always needed.
    shared: bool,
    /// Previous process IDs that this cooler must also answer for.
    claims: BTreeSet<String>,
    /// The owner confirmed removal, or a provisional port record was merged.
    retired: bool,
    /// Reserved while opening, before the driver takes its seat.
    opening: bool,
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
        Cooler { key, info: self.info.clone(), id: self.id.clone(), shared: self.shared }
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
    /// Evidence of non-unique serials in saved settings or pending handbacks.
    duplicates: BTreeSet<String>,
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

    pub fn remember<'a>(&self, ids: impl Iterator<Item = &'a String>, family: &str) {
        let mut book = self.open();
        for id in ids {
            let Some((prefix, suffix)) = id.split_once(':') else { continue };
            if prefix != family {
                continue;
            }
            // A port-only ID has one '@'. A shared serial followed by a port has two.
            let shared = suffix
                .split_once('@')
                .filter(|(_, port)| port.contains('@'))
                .or_else(|| suffix.rsplit_once('#').filter(|(_, n)| n.parse::<usize>().is_ok_and(|n| n >= 2)));
            if let Some((number, _)) = shared
                && book.duplicates.len() < MAX_IDENTITIES
            {
                book.duplicates.insert(number.into());
            }
        }
    }

    /// A unique serial follows a move. Shared serials stay with their ports.
    /// A failed read at a known port does not erase the earlier serial.
    pub fn update(&self, found: Vec<HidInfo>, family: &str, location: impl Fn(&HidInfo) -> String) -> (Vec<Cooler>, bool) {
        let Book { known, incomplete, unseen, duplicates } = &mut *self.open();
        *incomplete = false;
        let mut seen = BTreeSet::new();
        let mut shared = duplicates.clone();
        shared.extend(known.iter().filter(|k| k.shared).filter_map(|k| serial(&k.info)).map(str::to_owned));
        for number in found.iter().filter_map(serial) {
            if !seen.insert(number) {
                shared.insert(number.to_owned());
            }
        }
        // The same place, unless it says itself that it is another one.
        let same_port = |a: &HidInfo, b: &HidInfo| a.product_id == b.product_id && a.path.eq_ignore_ascii_case(&b.path);
        let mut keys = vec![None; found.len()];
        for (at, info) in found.iter().enumerate() {
            // Prefer a matching serial over a nameless record from an earlier scan.
            let same = |k: &Known| {
                same_port(&k.info, info) && (serial(&k.info) == serial(info) || serial(&k.info).is_none() || serial(info).is_none())
            };
            keys[at] = known
                .iter()
                .enumerate()
                .filter(|(i, k)| same(k) && !keys.contains(&Some(*i)))
                .min_by_key(|(_, k)| (k.gone.is_some(), serial(&k.info) != serial(info)))
                .map(|(i, _)| i);
        }
        // A known sibling can have a missing serial on this scan.
        for (key, info) in keys.iter().zip(&found) {
            if serial(info).is_none()
                && let Some(number) = key.and_then(|i| serial(&known[i].info))
                && !seen.insert(number)
            {
                shared.insert(number.to_owned());
            }
        }
        for (at, info) in found.iter().enumerate() {
            let Some(number) = serial(info).filter(|s| !shared.contains(*s)) else { continue };
            // A unique serial can move to a port that reported no serial on
            // the first scan. Do not split one controller into two records.
            let provisional = keys[at];
            if provisional.is_some_and(|i| {
                let k = &known[i];
                serial(&k.info).is_some() || k.opening || k.seats > 0 || k.is_owed
            }) {
                continue;
            }
            let same = |k: &Known| k.info.product_id == info.product_id && serial(&k.info) == Some(number);
            if let Some(previous) = known.iter().enumerate().position(|(i, k)| same(k) && !keys.contains(&Some(i))) {
                if let Some(port) = provisional {
                    known[port].retired = true;
                    let alias = known[port].id.clone();
                    known[previous].claims.insert(alias);
                }
                keys[at] = Some(previous);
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
            let mut whole = info.clone();
            if serial(&info).is_none()
                && let Some(number) = known.get(key).and_then(|k| serial(&k.info))
            {
                whole.serial = Some(number.to_owned());
            }
            let port = format!("{family}:{}", location(&info));
            let is_shared = serial(&whole).is_some_and(|s| shared.contains(s));
            let id = match serial(&whole) {
                Some(s) if is_shared => format!("{family}:{s}@{}", info.place()),
                Some(s) => format!("{family}:{s}"),
                None => port.clone(),
            };
            // The host starts and stops control loops by ID. Keep the original
            // until its owner has left and the handback has been confirmed.
            let id = match known.get(key) {
                Some(k) if k.seats > 0 || k.opening || k.is_owed => k.id.clone(),
                _ => id,
            };
            if known.iter().enumerate().any(|(i, k)| i != key && k.id == id) {
                *incomplete = true;
                continue;
            }
            if key == known.len() {
                known.push(Known {
                    info: info.clone(),
                    id: id.clone(),
                    shared: is_shared,
                    claims: BTreeSet::new(),
                    retired: false,
                    opening: false,
                    gone: None,
                    seats: 0,
                    is_owed: false,
                    touched: 0,
                    confirmed: None,
                    settled: None,
                    spoke: None,
                    deserted: None,
                    has_failed: false,
                });
            }
            if let Some(k) = known.get_mut(key) {
                // The host may have recorded the old port ID in this process,
                // before the first successful serial read.
                if k.id == port && k.id != id {
                    k.claims.insert(k.id.clone());
                }
                k.id = id;
                k.shared = is_shared;
                k.retired = false;
                let mut recovered = false;
                for claim in [&k.id, &port] {
                    if unseen.remove(claim) {
                        k.claims.insert(claim.clone());
                        recovered = true;
                    }
                }
                if recovered {
                    k.is_owed = true;
                    k.touch();
                }
                k.info = whole;
                coolers.push(Cooler { key, info, id: k.id.clone(), shared: k.shared });
            }
        }
        (coolers, *incomplete)
    }

    pub fn incomplete(&self) -> bool {
        self.open().incomplete
    }

    pub fn recover(&self, pending: &BTreeSet<String>, family: &str) {
        self.remember(pending.iter(), family);
        let belongs = |id: &&String| id.split_once(':').is_some_and(|(prefix, _)| prefix == family);
        self.open().unseen.extend(pending.iter().filter(belongs).cloned());
    }

    pub fn has_claim(&self, key: usize, id: &str) -> bool {
        self.open().known.get(key).is_some_and(|k| k.claims.contains(id))
    }

    pub fn confirmed_handbacks(&self) -> Vec<String> {
        let book = self.open();
        let mut ids = BTreeSet::new();
        for k in &book.known {
            if !k.retired && !k.opening && k.seats == 0 && k.is_safe() {
                ids.insert(k.id.clone());
                ids.extend(k.claims.iter().cloned());
            }
        }
        ids.into_iter().collect()
    }

    /// Never recycle the key, even for a device the owner has removed. If it
    /// returns, a scan makes it eligible for ordinary rescue again.
    pub fn forget_absent(&self, id: &str) -> bool {
        let mut book = self.open();
        let matches = |k: &Known| k.id == id || k.claims.contains(id);
        // Another unidentified cooler can be the missing serial. A port ID
        // can instead be ruled out by its location alone.
        let uncertain = |k: &Known| match id.rsplit_once('@') {
            Some((_, path)) => k.info.place().ends_with(&format!("@{path}")),
            None => {
                serial(&k.info).is_none() || k.info.input_len == 0 || k.id.strip_prefix(id).is_some_and(|suffix| suffix.starts_with('@'))
            }
        };
        if book.incomplete
            || book
                .known
                .iter()
                .any(|k| (matches(k) && (k.opening || k.seats > 0 || k.gone.is_none())) || (k.gone.is_none() && uncertain(k)))
        {
            return false;
        }
        let mut retired = book.unseen.remove(id);
        for k in book.known.iter_mut().filter(|k| !k.retired && matches(k)) {
            k.retired = true;
            k.is_owed = false;
            k.claims.clear();
            k.touch();
            retired = true;
        }
        retired
    }

    pub fn unseen(&self, id: Option<&str>) -> bool {
        let book = self.open();
        id.map_or_else(|| !book.unseen.is_empty(), |id| book.unseen.contains(id))
    }

    /// Those that may be in software mode, by where they were last seen.
    pub fn unsafe_ones(&self) -> Vec<Cooler> {
        let book = self.open();
        book.known.iter().enumerate().filter(|(_, k)| !k.retired && !k.is_safe()).map(|(key, k)| k.cooler(key)).collect()
    }

    /// Whether one is gone that may be in software mode. One that this process controls counts only if `ours`: otherwise the one who does
    /// that will notice. `matters` is asked about each.
    pub fn is_one_lost(&self, ours: bool, matters: impl Fn(&Cooler) -> bool) -> bool {
        let lost: Vec<_> = {
            let book = self.open();
            let lost = |k: &Known| !k.retired && k.gone.is_some() && !k.is_safe() && (ours || k.seats == 0);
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

    /// How many are still the family's responsibility.
    pub fn count(&self) -> usize {
        self.open().known.iter().filter(|k| !k.retired).count()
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

    /// Prevent two callers from passing the same check before either takes a seat.
    /// No ledger lock is held during device I/O or a failed setup's rollback.
    pub fn begin(&self, cooler: &Cooler) -> Option<Opening<'_>> {
        let mut book = self.open();
        let k = book.known.get(cooler.key)?;
        if k.gone.is_some()
            || k.id != cooler.id
            || k.shared != cooler.shared
            || !k.info.path.eq_ignore_ascii_case(&cooler.info.path)
            || book
                .known
                .iter()
                .any(|other| (other.opening || other.seats > 0) && (other.id == k.id || other.info.path.eq_ignore_ascii_case(&k.info.path)))
        {
            return None;
        }
        book.known[cooler.key].opening = true;
        Some(Opening { ledger: self, key: cooler.key })
    }
}

pub(crate) struct Opening<'a> {
    ledger: &'a Ledger,
    key: usize,
}

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        self.ledger.change(self.key, |k| k.opening = false);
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
