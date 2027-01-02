// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    device::{CoolerRescue, CoolingDevice, DeviceError, DeviceResult, Family, Fault, Found, Handback, Which},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
    option::Options,
};

use crate::{
    Voice,
    ledger::{Cooler, Ledger, Seat, serial},
};

const CORSAIR: u16 = 0x1b1c;

/// What one cooler may take of the time that all of them share.
const EACH: Duration = Duration::from_millis(500);

/// Whoever has not listened for this long has to begin again.
#[cfg(not(test))]
pub(crate) const DEAF: Duration = Duration::from_secs(5);
#[cfg(test)]
pub(crate) const DEAF: Duration = Duration::from_millis(300);

/// How long to listen before another attempt to hand back a cooler that nobody controls. Whoever has come back since would be heard in this
/// time: iCUE asks every second.
const AGAIN: Duration = Duration::from_millis(1500);

/// How long to wait for one reply. On a busy PC no time at all could mean not to look.
const MOMENT: Duration = Duration::from_millis(100);

/// So many replies that they are not just one question from somebody who takes a look. iCUE gets a dozen every second.
const ENOUGH: u32 = 3;

/// One cooler, and what is around it.
pub struct Situation<'a> {
    /// For its `DeviceIdentity`.
    pub id: &'a str,
    pub info: &'a HidInfo,
    pub is_tested: bool,
    /// Every Corsair device in this PC.
    pub all: &'a [HidInfo],
    /// What the user has set for this cooler.
    pub options: &'a Options,
}

/// How a cooler gets to where it is safe without a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Safety {
    /// It can be asked who decides, and told to decide itself. So it is asked again and again, whatever is known about it.
    Asked,
    /// It goes on with the last speed for ever, and cannot say whose that is. Once it has been told a speed that is always enough, that counts
    /// until somebody may have changed it. Telling it again would undo what its owner has chosen for the time without noCUE.
    Told,
    /// It follows a rule by itself, and whatever noCUE sets there is safe for ever. There is never anything to give back, so nobody opens a
    /// second connection to it, which could be dangerous.
    Lasting,
}

/// What is special about a family of coolers.
pub trait Model: Send + Sync {
    /// For messages, for example "Commander Core".
    fn name(&self) -> &str;

    /// Whether this is the interface through which one of them is controlled. Also if Windows did not allow a closer look: then its lengths
    /// are 0.
    fn is_cooler(&self, info: &HidInfo) -> bool;

    /// What to call it until it has said itself what it is.
    fn describe(&self, info: &HidInfo) -> String;

    /// See `Family::products`.
    fn products(&self) -> Vec<u16> {
        Vec::new()
    }

    /// Whether somebody has seen noCUE work with this very model. Nothing is sent to any other until the user agrees.
    fn is_tested(&self, info: &HidInfo) -> bool;

    /// The first part of its id, for example "commander-core".
    fn prefix(&self) -> &str;

    /// The port identity to use when there is no usable serial number.
    fn serialless_id(&self, info: &HidInfo) -> String {
        info.place()
    }

    fn safety(&self) -> Safety;

    /// Takes control, with everything at full speed. `seat.take()` comes right before the first command that may change who decides, and
    /// nothing is changed on a cooler that does not answer. If this fails or panics, `release` follows on the same connection.
    fn take(&self, voice: Voice, seat: Seat, situation: &Situation<'_>, limit: &Limit) -> DeviceResult<Arc<dyn CoolingDevice>>;

    /// Makes sure that it runs well without any program, and says whether it did not until now. On a connection of its own, while another one
    /// may be stuck. Asks before it tells, if there is anything to ask. But a cooler may hear everything although nobody hears its answers,
    /// so waiting for one must not cost the time for the command. And if `has_failed` it is told first: the last attempt did not work, and if
    /// every call into Windows is slow, there may be no time for a question. `is_taken` is asked right before the first command: true for one
    /// that this process is taking over at that moment, and then nothing is sent.
    fn release(&self, voice: &Voice, limit: &Limit, has_failed: bool, is_taken: &dyn Fn() -> bool) -> DeviceResult<bool>;

    /// Whether only somebody who controls such a cooler gets this reply, and not somebody who takes a look at it, or frees it.
    fn is_sign_of_control(&self, info: &HidInfo, report: &[u8]) -> bool;
}

/// A handle that nothing is sent through.
struct Ear {
    key: usize,
    hid: Box<dyn HidConnection>,
    since: Instant,
    last: Instant,
    replies: u32,
}

impl Drop for Ear {
    fn drop(&mut self) {
        self.hid.close();
    }
}

enum Heard {
    Somebody,
    /// Closing a handle can take as long as Windows likes, so whoever has something to say does that first.
    Nobody(Ear),
    NothingYet,
}

/// All coolers of one family. Clones know the same.
pub struct Coolers<M> {
    model: Arc<M>,
    hid: Arc<dyn HidSystem>,
    ledger: Arc<Ledger>,
    ears: Arc<Mutex<Vec<Ear>>>,
    /// How many times all of them were looked after. Each time another one comes first, so that one that gets somebody stuck does not keep
    /// the next one from the rest.
    rounds: Arc<AtomicUsize>,
    /// What the user has allowed or forbidden, by id. `None` as long as nobody can say.
    control: Arc<Mutex<Option<BTreeMap<String, bool>>>>,
    priority: Arc<OnceLock<fn()>>,
}

impl<M> Clone for Coolers<M> {
    fn clone(&self) -> Self {
        Self {
            model: self.model.clone(),
            hid: self.hid.clone(),
            ledger: self.ledger.clone(),
            ears: self.ears.clone(),
            rounds: self.rounds.clone(),
            control: self.control.clone(),
            priority: self.priority.clone(),
        }
    }
}

impl<M: Model> Coolers<M> {
    pub fn new(model: M, hid: Arc<dyn HidSystem>) -> Self {
        let model = Arc::new(model);
        Self {
            model,
            hid,
            ledger: Arc::default(),
            ears: Arc::default(),
            rounds: Arc::default(),
            control: Arc::default(),
            priority: Arc::default(),
        }
    }

    /// Known coolers present, all Corsair devices, and whether any cooler could not be tracked.
    fn look(&self) -> DeviceResult<(Vec<Cooler>, Vec<HidInfo>, bool)> {
        Ok(self.record(self.hid.enumerate(CORSAIR)?))
    }

    fn record(&self, all: Vec<HidInfo>) -> (Vec<Cooler>, Vec<HidInfo>, bool) {
        let mut coolers: Vec<_> = all.iter().filter(|info| info.vendor_id == CORSAIR && self.model.is_cooler(info)).cloned().collect();
        // Keep unexamined collections for the way back, but do not let them hide a usable one.
        let is_unknown = |info: &HidInfo| info.input_len == 0 || info.output_len == 0;
        coolers.sort_by_key(is_unknown);
        let (mut coolers, incomplete) = self.ledger.update(coolers, self.model.prefix(), |info| self.model.serialless_id(info));
        // In the order in which they came, whatever Windows makes of it when one was gone for a moment.
        coolers.sort_by_key(|cooler| (is_unknown(&cooler.info), cooler.key));
        (coolers, all, incomplete && self.model.safety() != Safety::Lasting)
    }

    fn is_tested(&self, cooler: &Cooler) -> bool {
        self.model.is_tested(&cooler.info) && !cooler.shared && self.is_permitted(cooler) == Some(true)
    }

    /// `None` if nobody can say.
    fn is_permitted(&self, cooler: &Cooler) -> Option<bool> {
        let control = self.control.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let prefix = self.model.prefix();
        let answer = |id: &str| control.as_ref()?.get(id).copied();
        let number = serial(&cooler.info);
        let location = self.model.serialless_id(&cooler.info);
        let port = format!("{prefix}:{location}");
        let ours = |id: &str| id.split_once(':').is_some_and(|(family, suffix)| family == prefix && !suffix.contains('@'));
        // A refusal under the serial must survive a failed descriptor read, including
        // for a model which normally needs no permission. The converse holds at the port.
        if answer(&cooler.id) == Some(false) || answer(&port) == Some(false) {
            return Some(false);
        }
        if number.is_none()
            && control.as_ref().is_some_and(|entries| {
                entries.iter().any(|(id, may)| {
                    !may && ((ours(id) && !self.ledger.is_there(id))
                        || (id.starts_with(&format!("{prefix}:")) && id.ends_with(&format!("@{}", cooler.info.place()))))
                })
            })
        {
            return Some(false);
        }
        if cooler.shared {
            // An old unsuffixed permission or enumeration-order suffix never chooses a sibling.
            return Some(cooler.id.ends_with(&format!("@{}", cooler.info.place())) && answer(&cooler.id) == Some(true));
        }
        if number.is_some_and(|s| answer(&format!("{prefix}:{s}")) == Some(false)) {
            return Some(false);
        }
        if let Some(answer) = answer(&cooler.id) {
            return Some(answer);
        }
        if self.model.is_tested(&cooler.info) {
            return Some(true);
        }
        // One that does not say its serial number right now could be the one that its owner has allowed, under another name.
        let is_missing = |(id, may): (&String, &bool)| *may && ours(id) && !self.ledger.is_there(id);
        let may_be_another = control?.iter().any(is_missing) && number.is_none();
        (!may_be_another).then_some(false)
    }

    /// Nothing is sent to one that the user has not allowed. But if noCUE has had it until now, it has to go back first. One that looks after
    /// itself whatever happens needs nobody. `None` if nobody can say.
    fn is_our_business(&self, cooler: &Cooler) -> Option<bool> {
        if self.model.safety() == Safety::Lasting {
            Some(false)
        } else if self.ledger.is_owed(cooler.key) {
            Some(true)
        } else {
            self.is_permitted(cooler)
        }
    }

    /// Whoever talks to a cooler does not listen to it any more. But closing a handle can take long, so that comes after what he has to say.
    fn take_ear(&self, key: usize) -> Option<Ear> {
        let mut ears = self.ears.lock().unwrap_or_else(PoisonError::into_inner);
        let at = ears.iter().position(|ear| ear.key == key)?;
        Some(ears.swap_remove(at))
    }

    fn voice(&self, cooler: &Cooler, limit: &Limit) -> DeviceResult<Voice> {
        limit.check()?;
        let voice = Voice::new(self.hid.open(&cooler.info)?, self.ledger.clone(), cooler.key);
        limit.check().inspect_err(|_| voice.close())?;
        Ok(voice)
    }

    fn setup(&self, cooler: &Cooler, all: &[HidInfo], options: &Options, limit: &Limit) -> DeviceResult<Arc<dyn CoolingDevice>> {
        let _ear = self.take_ear(cooler.key);
        let voice = self.voice(cooler, limit)?;
        let seat = self.ledger.seat(cooler.key);
        let is_tested = self.is_tested(cooler);
        let situation = Situation { id: &cooler.id, info: &cooler.info, is_tested, all, options };
        let setup = catch_unwind(AssertUnwindSafe(|| self.model.take(voice.clone(), seat.clone(), &situation, limit)))
            .unwrap_or_else(|_| Err(DeviceError::lost("Cooler setup failed.")));
        if setup.is_err() {
            // A lost reply may hide a successful takeover. Roll back even on ordinary stop, but once
            // control has passed to somebody else only the supervisor may decide to rescue this cooler.
            seat.leave();
            let stamp = seat.stamp();
            let limit = limit.cleanup(EACH);
            if !limit.is_stopped()
                && catch_unwind(AssertUnwindSafe(|| self.model.release(&voice, &limit, false, &|| false))).is_ok_and(|r| r.is_ok())
            {
                seat.confirm(stamp);
            }
            voice.close();
        }
        setup
    }

    /// Takes over a cooler as `setup` does, but says nothing to it. For tests.
    #[doc(hidden)]
    pub fn take_seat(&self, path: &str) -> Seat {
        let known = self.ledger.unsafe_ones();
        let seat = self.ledger.seat(known.iter().find(|cooler| cooler.info.path == path).map_or(0, |cooler| cooler.key));
        seat.take();
        seat
    }

    fn ear(&self, cooler: &Cooler) -> DeviceResult<Ear> {
        let hid = self.hid.open(&cooler.info)?;
        Ok(Ear { key: cooler.key, hid, since: Instant::now(), last: Instant::now(), replies: 0 })
    }

    /// How many replies are there, or come in this time, although nothing was sent through this handle. Somebody else must have asked.
    fn overhear(&self, ear: &Ear) -> DeviceResult<u32> {
        let info = ear.hid.info();
        let (limit, mut report, mut replies) = (Limit::time_only(MOMENT), vec![0; info.input_len], 0);
        while replies < ENOUGH {
            match ear.hid.read(&mut report, &limit) {
                Ok(count) => {
                    let report = report.get(..count).unwrap_or_default();
                    replies += u32::from(count == info.input_len && self.model.is_sign_of_control(info, report));
                }
                Err(e) if e.fault == Fault::Timeout => break,
                Err(e) => return Err(e),
            }
        }
        Ok(replies)
    }

    /// Whether anybody talks to a cooler. Windows gives a copy of every reply to everybody who has it open.
    fn listen(&self, cooler: &Cooler, patience: Duration, since: Instant) -> DeviceResult<Heard> {
        let ear = self.take_ear(cooler.key).filter(|ear| ear.since >= since && ear.last.elapsed() < DEAF);
        let ear = if let Some(mut ear) = ear {
            let replies = self.overhear(&ear)?;
            ear.replies += replies;
            // Not if it could have been this process itself. One of its threads may still be busy with this cooler.
            let is_foreign = !self.ledger.has_spoken_since(cooler.key, ear.since);
            let patience = if self.ledger.is_deserted(cooler.key) { patience.min(AGAIN) } else { patience };
            if ear.replies >= ENOUGH && is_foreign {
                self.ledger.heard(cooler.key);
                return Ok(Heard::Somebody);
            }
            if ear.since.elapsed() >= patience && replies == 0 {
                self.ledger.desert(cooler.key);
                return Ok(Heard::Nobody(ear));
            }
            if is_foreign {
                ear.last = Instant::now();
                ear
            } else {
                self.ear(cooler)?
            }
        } else {
            self.ear(cooler)?
        };
        self.ears.lock().unwrap_or_else(PoisonError::into_inner).push(ear);
        Ok(Heard::NothingYet)
    }

    /// True if it was not safe until now.
    fn release(&self, cooler: &Cooler, which: Which, limit: &Limit) -> DeviceResult<bool> {
        let _ear = self.take_ear(cooler.key);
        let limit = if self.ledger.count() > 1 { limit.at_most(EACH) } else { limit.clone() };
        let stamp = self.ledger.stamp(cooler.key);
        let has_failed = self.ledger.has_failed(cooler.key);
        // Until it has gone well.
        self.ledger.set_failed(cooler.key, true);
        let voice = self.voice(cooler, &limit)?;
        let is_taken = || which == Which::Others && self.ledger.is_ours(cooler.key);
        let result = catch_unwind(AssertUnwindSafe(|| self.model.release(&voice, &limit, has_failed, &is_taken)))
            .unwrap_or_else(|_| Err(DeviceError::lost("Handing back the cooler failed.")));
        if result.is_ok() {
            self.ledger.set_failed(cooler.key, false);
            self.ledger.confirm(cooler.key, stamp);
        }
        voice.close();
        result
    }

    fn look_after(&self, cooler: &Cooler, which: Which, limit: &Limit) -> Handback {
        let is_spared = || which == Which::Others && self.ledger.is_ours(cooler.key);
        match self.is_our_business(cooler) {
            Some(true) => {}
            Some(false) => return Handback::Done { rescued: false },
            // Perhaps the last noCUE had it, and perhaps this one must not touch it.
            None => return Handback::Failed,
        }
        // While somebody else may control it, that it was told once says nothing: only listening shows whether anybody has changed it since.
        let is_told = self.model.safety() == Safety::Told && !matches!(which, Which::Silent { .. }) && self.ledger.is_safe(cooler.key);
        if is_told || is_spared() {
            return Handback::Done { rescued: false };
        }
        if let Which::Unheard { since } = which
            && self.ledger.was_heard_since(cooler.key, since)
        {
            return Handback::Controlled;
        }
        let mut _ear = None;
        if let Which::Silent { patience, since } = which {
            if self.ledger.is_settled_since(cooler.key, since, patience) {
                return if self.ledger.is_safe(cooler.key) { Handback::Done { rescued: false } } else { Handback::Controlled };
            }
            match self.listen(cooler, patience, since) {
                Ok(Heard::Nobody(ear)) => _ear = Some(ear),
                Ok(Heard::Somebody) => return Handback::Controlled,
                Ok(Heard::NothingYet) => return Handback::Listening,
                Err(_) => return Handback::Failed,
            }
        }
        match self.release(cooler, which, limit) {
            Ok(rescued) => Handback::Done { rescued },
            // This process may have taken it over meanwhile.
            Err(_) if is_spared() => Handback::Done { rescued: false },
            Err(_) => Handback::Failed,
        }
    }

    fn look_after_one(&self, id: &str, limit: &Limit) -> Handback {
        // First where it was last seen. Looking for devices takes longer, and Windows could get stuck in it.
        let of = |coolers: Vec<Cooler>| coolers.into_iter().find(|cooler| cooler.id == id || self.ledger.has_claim(cooler.key, id));
        let last = of(self.ledger.unsafe_ones());
        if let Some(cooler) = &last {
            let result = self.look_after(cooler, Which::Others, limit);
            if result != Handback::Failed {
                return result;
            }
        }
        let Ok((found, _, incomplete)) = self.look() else { return Handback::Failed };
        match (of(found), last) {
            // It has failed there a moment ago.
            (Some(cooler), Some(last)) if cooler.info == last.info => Handback::Failed,
            (Some(cooler), _) => self.look_after(&cooler, Which::Others, limit),
            // It is gone, and nobody knows how it was left.
            (None, Some(_)) => Handback::Failed,
            (None, None) if incomplete || self.ledger.unseen(Some(id)) => Handback::Failed,
            (None, None) => Handback::NoCooler,
        }
    }

    /// Start the known rescues before searching. A hung search must not strand a known cooler, and a hung
    /// cooler must not prevent discovery of a second one. Every listener shares the same sleep deadline.
    fn look_after_all(&self, which: Which, limit: &Limit) -> Handback {
        // Bound the extra threads even if Windows returns many unusable collections. Rotate the ones
        // that get first choice, and keep a blocked driver visible to the calling watchdog.
        const WORKERS: usize = 16;
        let round = self.rounds.fetch_add(1, Ordering::Relaxed);
        let in_turn = |mut coolers: Vec<Cooler>| {
            let first = round % coolers.len().max(1);
            coolers.rotate_left(first);
            coolers
        };
        let known = if which == Which::Others { vec![] } else { in_turn(self.ledger.unsafe_ones()) };
        let ask = |c: &Cooler| {
            if limit.check().is_err() {
                return Handback::Failed;
            }
            catch_unwind(AssertUnwindSafe(|| self.look_after(c, which, limit))).unwrap_or(Handback::Failed)
        };
        let seen = thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            let mut workers = 0;
            let mut start = |c: &Cooler| {
                if workers >= WORKERS {
                    return false;
                }
                let (tx, c, ask) = (tx.clone(), c.clone(), &ask);
                let job = move || {
                    if let Some(priority) = self.priority.get() {
                        priority();
                    }
                    let _ = tx.send((ask(&c), c.info));
                };
                let started = thread::Builder::new().spawn_scoped(scope, job).is_ok();
                workers += usize::from(started);
                started
            };
            let mut results = Vec::new();
            for c in &known {
                if !start(c) {
                    results.push((ask(c), c.info.clone()));
                }
            }
            // Give known devices a chance to answer at the old address before a scan can replace it.
            // While listening, do not let a stuck scan prevent the next listen. A blocked release, on
            // the other hand, must not stand in the way of a second device we have never seen.
            let first = limit.at_most(MOMENT + Duration::from_millis(50));
            while results.len() < known.len() {
                let Ok(result) = rx.recv_timeout(first.remaining()) else { break };
                results.push(result);
            }
            if results.len() == known.len() && is_any(&results, Handback::Listening) && !is_any(&results, Handback::Failed) {
                return Ok(None);
            }
            let (found, _, incomplete) = self.look()?;
            let found = in_turn(found);
            // A moved device must not be opened twice at the same time.
            let mut here = Vec::new();
            for c in found.iter().filter(|c| known.iter().all(|old| old.key != c.key)) {
                if here.is_empty() || !start(c) {
                    here.push(c);
                }
            }
            drop(tx);
            results.extend(here.into_iter().map(|c| (ask(c), c.info.clone())));
            results.extend(rx);
            Ok::<_, DeviceError>(Some((results, found, incomplete)))
        });
        let (mut results, found, incomplete) = match seen {
            Ok(Some(seen)) => seen,
            Ok(None) => return Handback::Listening,
            Err(_) => return Handback::Failed,
        };
        // One that has failed may be somewhere else by now.
        results.retain(|(result, info)| *result != Handback::Failed || found.iter().any(|cooler| cooler.info == *info));
        for cooler in found {
            // What another one in the same place, or with the same number, has confirmed does not count.
            if results.iter().all(|(_, info)| *info != cooler.info) {
                results.push((ask(&cooler), cooler.info));
            }
        }
        match () {
            () if incomplete
                || self.ledger.unseen(None)
                || is_any(&results, Handback::Failed)
                || self.ledger.is_one_lost(which != Which::Others, |cooler| self.is_our_business(cooler) != Some(false)) =>
            {
                Handback::Failed
            }
            () if is_any(&results, Handback::Listening) => Handback::Listening,
            () if self.ledger.count() == 0 => Handback::NoCooler,
            () if is_any(&results, Handback::Controlled) => Handback::Controlled,
            () => Handback::Done { rescued: is_any(&results, Handback::Done { rescued: true }) },
        }
    }
}

fn is_any(results: &[(Handback, HidInfo)], wanted: Handback) -> bool {
    results.iter().any(|(result, _)| *result == wanted)
}

impl<M: Model> Family<dyn CoolingDevice> for Coolers<M> {
    fn name(&self) -> &str {
        self.model.name()
    }

    fn products(&self) -> Vec<u16> {
        self.model.products()
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        // One that Windows does not let anybody look at cannot be used either. The rescue knows about it all the same.
        let usable = self.look()?.0.into_iter().filter(|cooler| cooler.info.input_len != 0);
        let found = |cooler: Cooler| Found {
            name: self.model.describe(&cooler.info),
            is_tested: self.is_tested(&cooler),
            parent: None,
            id: cooler.id,
        };
        Ok(usable.map(found).collect())
    }

    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn CoolingDevice>>> {
        limit.check()?;
        let (coolers, all, incomplete) = self.look()?;
        limit.check()?;
        let Some(cooler) = coolers.iter().find(|cooler| cooler.id == id) else {
            if incomplete {
                return Err(DeviceError::not_allowed("Too many cooler identities have appeared to track another safely."));
            }
            return Ok(None);
        };
        if self.is_permitted(cooler) != Some(true) {
            return Err(DeviceError::not_allowed("noCUE has not been allowed to control this cooler."));
        }
        let _opening =
            self.ledger.begin(cooler).ok_or_else(|| DeviceError::not_allowed("This cooler is already in use or has changed."))?;
        self.setup(cooler, &all, options, limit).map(Some)
    }
}

impl<M: Model> CoolerRescue for Coolers<M> {
    fn set_rescue_priority(&self, priority: fn()) {
        let _ = self.priority.set(priority);
    }

    fn hand_back(&self, which: Which, limit: &Limit) -> Handback {
        catch_unwind(AssertUnwindSafe(|| self.look_after_all(which, limit))).unwrap_or(Handback::Failed)
    }

    fn hand_back_one(&self, id: &str, limit: &Limit) -> Handback {
        catch_unwind(AssertUnwindSafe(|| self.look_after_one(id, limit))).unwrap_or(Handback::Failed)
    }

    fn is_concerned(&self) -> bool {
        (self.model.safety() != Safety::Lasting && (self.ledger.incomplete() || self.ledger.unseen(None)))
            || self.ledger.unsafe_ones().iter().any(|cooler| self.is_our_business(cooler) != Some(false))
    }

    fn permit(&self, control: Option<&BTreeMap<String, bool>>) {
        if let Some(control) = control {
            self.ledger.remember(control.keys(), self.model.prefix());
        }
        *self.control.lock().unwrap_or_else(PoisonError::into_inner) = control.cloned();
    }

    fn remember_identities(&self, ids: &std::collections::BTreeSet<String>) {
        self.ledger.remember(ids.iter(), self.model.prefix());
    }

    fn confirmed_handbacks(&self) -> Vec<String> {
        self.ledger.confirmed_handbacks()
    }

    fn forget_absent(&self, id: &str) -> bool {
        if self.model.safety() == Safety::Lasting || !id.split_once(':').is_some_and(|(family, _)| family == self.model.prefix()) {
            return false;
        }
        let Ok(all) = self.hid.enumerate_fresh(CORSAIR) else { return false };
        let (_, _, incomplete) = self.record(all);
        !incomplete && self.ledger.forget_absent(id)
    }

    fn recover(&self, pending: &std::collections::BTreeSet<String>) {
        if self.model.safety() != Safety::Lasting {
            self.ledger.recover(pending, self.model.prefix());
        }
    }

    fn distrust(&self) {
        self.ledger.touch_all();
    }
}
