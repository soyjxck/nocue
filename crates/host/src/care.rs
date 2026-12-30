// SPDX-License-Identifier: GPL-3.0-or-later
//! Somebody has to look after every cooler: noCUE, another program, or the cooler itself. One thread asks the coolers, and everybody who has
//! to be sure waits for it. So nobody else can get stuck in a driver, and nothing is asked twice at the same time.
//!
//! Whoever asks gets an answer of his own, from a look that began after that. What somebody else was told a moment ago says nothing. And
//! nothing goes on that nobody waits for any more: it could take a cooler from a loop that has begun since.
use crate::{attempt, emergency::Guard, lock, ms, platform, spawn, telemetry::Hub};
use nocue_core::{
    device::{CoolerRescue, Handback, Which},
    limit::Limit,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError},
    thread,
    time::{Duration, Instant},
};

/// What one look may take. One cooler that does not answer costs half a second.
const LOOK: Duration = ms(700);
/// How long to wait for one: another one may have begun just before.
pub(crate) const PATIENCE: Duration = ms(1600);
/// A cooler that was reset is back within a second or two. After this long without any there is none.
const NONE: Duration = ms(2200);

/// Which coolers to look at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Ask {
    /// All of them.
    All,
    /// Those that nobody talks to for this long, while another program may control them.
    Silent(Duration),
    /// Those that noCUE does not control, while it controls one.
    Others,
}

impl Ask {
    /// The same question, so that one look answers both. The most urgent ones come first.
    fn rank(self) -> u8 {
        match self {
            Self::All => 0,
            Self::Silent(_) => 1,
            Self::Others => 2,
        }
    }
}

struct Caller {
    ask: Ask,
    until: Instant,
    /// The look that is under way is for him.
    is_served: bool,
    answer: Option<Handback>,
}

#[derive(Default)]
struct Desk {
    /// By number, in the order in which they came.
    callers: BTreeMap<u64, Caller>,
    last: u64,
    /// Since when a look is under way.
    busy: Option<Instant>,
    /// Since when no look has found a cooler, and none was ever there.
    none: Option<Instant>,
    /// Listening takes several looks. Which doubts this round is about, and since when.
    round: Option<(u64, Instant)>,
    over: bool,
}

impl Desk {
    /// The thread that asks is not coming back from a driver.
    fn is_stuck(&self) -> bool {
        self.busy.is_some_and(|since| since.elapsed() > LOOK + ms(300))
    }
}

pub(crate) struct Care {
    hub: Arc<Hub>,
    guard: Arc<Guard>,
    desk: Mutex<Desk>,
    changed: Condvar,
    rescue: OnceLock<Arc<dyn CoolerRescue>>,
}

/// Every cooler that is there is looked after.
fn is_done(result: Handback) -> bool {
    matches!(result, Handback::Done { .. } | Handback::Controlled)
}

/// The same, or there is none.
pub(crate) fn is_good(result: Handback) -> bool {
    is_done(result) || result == Handback::NoCooler
}

/// A place in the queue. Whoever goes away for whatever reason is not waited for.
struct Ticket<'a>(&'a Care, u64);
impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        lock(&self.0.desk).callers.remove(&self.1);
    }
}

impl Care {
    pub fn new(hub: Arc<Hub>, guard: Arc<Guard>) -> Arc<Self> {
        Arc::new(Self { hub, guard, desk: Mutex::default(), changed: Condvar::new(), rescue: OnceLock::new() })
    }

    pub fn start(self: &Arc<Self>, rescue: Arc<dyn CoolerRescue>) -> Result<(), String> {
        let _ = self.rescue.set(rescue.clone());
        let care = self.clone();
        spawn("care", move || {
            if attempt(|| care.work(&*rescue)).is_none() {
                care.guard.alarm();
            }
        })
        .map(|_| ())
    }

    pub fn finish(&self) {
        lock(&self.desk).over = true;
        self.changed.notify_all();
    }

    /// Another program may have controlled any of them until now. At once, not with the next look: a loop may say its last word before that, and it
    /// has to count.
    pub fn distrust(&self) {
        if let Some(rescue) = self.rescue.get() {
            let _ = attempt(|| rescue.distrust());
        }
    }

    fn work(&self, rescue: &dyn CoolerRescue) {
        platform::priority();
        let mut desk = lock(&self.desk);
        while !desk.over {
            let next = desk.callers.values().filter(|c| c.answer.is_none()).map(|c| c.ask).min_by_key(|ask| ask.rank());
            let Some(ask) = next else {
                desk = self.changed.wait(desk).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let mut patience = Duration::MAX;
            let mut until = Instant::now();
            for caller in desk.callers.values_mut().filter(|c| c.answer.is_none() && c.ask.rank() == ask.rank()) {
                caller.is_served = true;
                until = until.max(caller.until);
                if let Ask::Silent(time) = caller.ask {
                    patience = patience.min(time);
                }
            }
            let doubts = self.guard.debt.current();
            // If noCUE controls none of them, the others are all there are. Whoever takes one from now on raises a new doubt.
            let is_everybody = ask != Ask::Others || !self.guard.controls_any();
            let which = match ask {
                Ask::All => Which::All,
                Ask::Others => Which::Others,
                Ask::Silent(_) => {
                    let since = desk.round.filter(|(about, _)| *about == doubts).map_or_else(Instant::now, |(_, since)| since);
                    desk.round = Some((doubts, since));
                    Which::Silent { patience, since }
                }
            };
            desk.busy = Some(Instant::now());
            drop(desk);
            self.guard.care.beat();
            let is_owed = self.guard.debt.is_open();
            let limit = Limit::time_only(until.saturating_duration_since(Instant::now()).min(LOOK));
            let result = attempt(|| rescue.hand_back(which, &limit)).unwrap_or(Handback::Failed);
            let is_done = is_done(result);
            if is_done && is_everybody {
                self.guard.debt.settle(doubts);
            }
            self.guard.care.park();
            self.hub.looked_after(ask == Ask::Others, result, is_owed);
            desk = lock(&self.desk);
            desk.busy = None;
            desk.none = if result == Handback::NoCooler { desk.none.or_else(|| Some(Instant::now())) } else { None };
            if is_done {
                desk.round = None;
            }
            for caller in desk.callers.values_mut() {
                if std::mem::take(&mut caller.is_served) {
                    caller.answer = Some(result);
                }
            }
            self.changed.notify_all();
        }
    }

    fn wait<'a>(&'a self, desk: MutexGuard<'a, Desk>) -> MutexGuard<'a, Desk> {
        self.changed.wait_timeout(desk, ms(10)).unwrap_or_else(PoisonError::into_inner).0
    }

    /// One look that begins after this call. `Failed` when it does not come to an end by then, when the caller gives up, or when there is
    /// nobody left to do it.
    fn look_until(&self, ask: Ask, until: Instant, gives_up: impl Fn() -> bool) -> Handback {
        let ticket = {
            let mut desk = lock(&self.desk);
            desk.last += 1;
            let number = desk.last;
            desk.callers.insert(number, Caller { ask, until, is_served: false, answer: None });
            Ticket(self, number)
        };
        self.changed.notify_all();
        let mut desk = lock(&self.desk);
        loop {
            if let Some(answer) = desk.callers.get(&ticket.1).and_then(|caller| caller.answer) {
                // The ticket takes the lock when it goes.
                drop(desk);
                return answer;
            }
            if Instant::now() >= until || desk.is_stuck() || gives_up() {
                drop(desk);
                return Handback::Failed;
            }
            desk = self.wait(desk);
        }
    }

    pub fn look(&self, ask: Ask, gives_up: impl Fn() -> bool) -> Handback {
        self.look_until(ask, Instant::now() + PATIENCE, gives_up)
    }

    /// Looks again and again until all of them are safe, or the time is over.
    pub fn settle(&self, ask: Ask, until: Instant) -> Handback {
        loop {
            let result = self.look_until(ask, until.min(Instant::now() + PATIENCE), || false);
            let (is_stuck, none) = {
                let desk = lock(&self.desk);
                (desk.is_stuck(), desk.none)
            };
            let is_over = is_stuck || Instant::now() + ms(50) >= until;
            // An empty look is as much as anybody can say if there is no time for more.
            let is_final = is_done(result) || result == Handback::NoCooler && none.is_some_and(|since| since.elapsed() >= NONE);
            if is_final || is_over {
                return result;
            }
            thread::sleep(ms(50));
        }
    }
}
