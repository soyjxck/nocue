// SPDX-License-Identifier: GPL-3.0-or-later
//! The watchdog. It uses nothing but atomics and threads that are running already. In particular it never takes a lock, opens a log, starts
//! a thread or calls the driver itself.
use crate::{attempt, ms, platform, spawn};
use nocue_core::{
    device::{CoolerRescue, Handback, Which},
    limit::Limit,
};
use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::SeqCst},
    },
    thread::{self, Thread},
    time::{Duration, Instant},
};

/// Whether a cooler may be in software mode without anybody who is known to control it, noCUE itself included. Each time that may have
/// happened is a doubt, and only a look at the coolers that began after it can settle it.
#[derive(Debug)]
pub(crate) struct Debt {
    doubts: AtomicU64,
    settled: AtomicU64,
}

impl Debt {
    /// There is a doubt from the start: nobody knows how the last noCUE left the cooler.
    fn new() -> Self {
        Self { doubts: 1.into(), settled: 0.into() }
    }
    pub fn raise(&self) {
        self.doubts.fetch_add(1, SeqCst);
    }
    /// All doubts there are now, for `settle`.
    pub fn current(&self) -> u64 {
        self.doubts.load(SeqCst)
    }
    pub fn settle(&self, doubts: u64) {
        self.settled.fetch_max(doubts, SeqCst);
    }
    pub fn is_settled(&self, doubts: u64) -> bool {
        self.settled.load(SeqCst) >= doubts
    }
    pub fn is_open(&self) -> bool {
        !self.is_settled(self.current())
    }
}

/// How often the watchdog looks.
pub(crate) const LOOK: Duration = ms(500);
/// How many looks in a row may find somebody silent while a cooler may depend on noCUE: 15 seconds.
pub(crate) const URGENT: u32 = 30;
/// The same if every cooler is known to be looked after: a minute. Then only noCUE itself suffers.
pub(crate) const CALM: u32 = 120;

/// How many coolers noCUE controls at most, each with a loop of its own. The watchdog has a place for each of them from the start.
pub(crate) const LOOPS: usize = 16;

/// How many threads can free the coolers. The last one that tried may be stuck in the driver.
const RESCUERS: usize = 2;
/// How long one of them may take for that, once he knows that nobody else controls them.
const RESCUE: Duration = ms(900);

const PARKED: u32 = u32::MAX;

/// How often the watchdog has looked since there was a sign of life from somebody who must never get stuck. Time that the PC spends asleep
/// does not count, because the watchdog sleeps as well.
pub(crate) struct Pulse(AtomicU32);

impl Pulse {
    const fn new() -> Self {
        Self(AtomicU32::new(PARKED))
    }
    pub fn beat(&self) {
        self.0.store(0, SeqCst);
    }
    /// Has nothing to do that could get stuck.
    pub fn park(&self) {
        self.0.store(PARKED, SeqCst);
    }
    pub fn look(&self) -> u32 {
        // A beat or a park at the same moment wins.
        self.0.try_update(SeqCst, SeqCst, |looks| (looks != PARKED).then(|| looks + 1)).map_or(0, |looks| looks + 1)
    }
}

pub(crate) struct Guard {
    pub debt: Debt,
    /// One for each loop that controls a cooler.
    pub loops: [Pulse; LOOPS],
    /// How many coolers this process controls, or is about to take over.
    control: AtomicUsize,
    /// Whoever decides who controls the cooler.
    pub keeper: Pulse,
    /// Whoever asks the coolers.
    pub care: Pulse,
    /// Everything until there is somebody who starts the loops.
    pub startup: Pulse,
    ending: AtomicBool,
    /// How many times somebody has asked for a rescue, how many of these somebody has begun with and has dealt with, and the last one that
    /// went well. Nobody does it unasked, or longer than somebody waits for it: a new loop may have begun since.
    asked: AtomicU64,
    taken: AtomicU64,
    answered: AtomicU64,
    went_well: AtomicU64,
    /// Until when somebody waits, in milliseconds since `born`.
    until: AtomicU64,
    born: Instant,
    /// Nothing is left to do but to end the process.
    finished: AtomicBool,
    /// The program ends by itself.
    done: AtomicBool,
    /// When somebody last began to look for iCUE and did not find it, in milliseconds since `born`. 0 if it was there, or nobody can say.
    alone: AtomicU64,
    /// How long a cooler has to be silent before it is taken for nobody's.
    patience: OnceLock<Duration>,
    rescuers: [OnceLock<Thread>; RESCUERS],
    reporter: OnceLock<Thread>,
    terminate: Arc<dyn Fn() + Send + Sync>,
}

impl Guard {
    pub fn new(terminate: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Arc::new(Self {
            debt: Debt::new(),
            loops: [const { Pulse::new() }; LOOPS],
            control: 0.into(),
            keeper: Pulse::new(),
            care: Pulse::new(),
            startup: Pulse::new(),
            ending: false.into(),
            asked: 0.into(),
            taken: 0.into(),
            answered: 0.into(),
            went_well: 0.into(),
            until: 0.into(),
            born: Instant::now(),
            finished: false.into(),
            done: false.into(),
            alone: 0.into(),
            patience: OnceLock::new(),
            rescuers: Default::default(),
            reporter: OnceLock::new(),
            terminate,
        })
    }

    pub fn start(
        self: &Arc<Self>,
        rescue: Arc<dyn CoolerRescue>,
        look: Duration,
        patience: Duration,
        on_alarm: impl FnOnce() + Send + 'static,
    ) -> Result<(), String> {
        let _ = self.patience.set(patience);
        for place in &self.rescuers {
            let (guard, rescue) = (self.clone(), rescue.clone());
            let rescuer = spawn("rescue", move || {
                platform::priority();
                while !guard.done.load(SeqCst) {
                    let asked = guard.asked.load(SeqCst);
                    // Whoever is first takes it.
                    if guard.taken.fetch_max(asked, SeqCst) >= asked {
                        thread::park();
                        continue;
                    }
                    if guard.frees_all(&*rescue) {
                        guard.went_well.fetch_max(asked, SeqCst);
                    }
                    guard.answered.fetch_max(asked, SeqCst);
                }
            })?;
            let _ = place.set(rescuer.thread().clone());
        }
        let guard = self.clone();
        let reporter = spawn("emergency log", move || {
            while !guard.is_ending() {
                if guard.done.load(SeqCst) {
                    return;
                }
                thread::park();
            }
            on_alarm();
        })?;
        let _ = self.reporter.set(reporter.thread().clone());
        let guard = self.clone();
        spawn("watchdog", move || {
            let ended = attempt(|| {
                platform::priority();
                while !guard.done.load(SeqCst) && !guard.is_ending() {
                    thread::sleep(look);
                    guard.look();
                }
            });
            if ended.is_none() {
                guard.alarm();
            }
        })?;
        Ok(())
    }

    /// Tries until nobody waits any more. A cooler that was reset may be back by then.
    fn frees_all(&self, rescue: &dyn CoolerRescue) -> bool {
        let since = Instant::now();
        let until = self.born + ms(self.until.load(SeqCst));
        let is_alarm = self.is_ending();
        let patience = self.patience();
        let mut is_safe = false;
        loop {
            let now = Instant::now();
            if now >= until {
                return is_safe;
            }
            let which = match is_alarm {
                false => Which::All,
                // Whoever talks to it now only takes a look at it, for example a tool that shows temperatures.
                true if self.is_alone() => Which::All,
                // iCUE may have the cooler by now, and whoever should have noticed is stuck.
                true if !is_safe && now < since + patience + RESCUE / 3 => Which::Silent { patience, since },
                // If nobody can say in time, the cooler comes first.
                true => Which::Unheard { since },
            };
            match attempt(|| rescue.hand_back(which, &Limit::time_only(until - now))) {
                Some(Handback::Controlled) => return true,
                Some(Handback::Done { .. } | Handback::NoCooler) => {
                    // Whoever is stuck may have sent a last command that only now gets through. Once more, before nobody looks any more.
                    if is_safe || !is_alarm {
                        return true;
                    }
                    is_safe = true;
                    thread::sleep(ms(100));
                }
                Some(Handback::Listening | Handback::Failed) | None => {
                    is_safe = false;
                    thread::sleep(ms(20));
                }
            }
        }
    }

    fn patience(&self) -> Duration {
        self.patience.get().copied().unwrap_or_default()
    }

    fn time(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.born).as_millis() as u64
    }

    /// What a look at the processes has shown that began at this moment. `None` if it says nothing any more.
    pub fn saw_icue(&self, since: Instant, is_there: Option<bool>) {
        self.alone.store(if is_there == Some(false) { self.time(since).max(1) } else { 0 }, SeqCst);
    }

    /// Whether iCUE was not there a moment ago: three seconds, usually. It takes longer than that from its start until it touches a cooler, and
    /// whoever looks for it does that every second, or every two and a half if a cooler keeps him waiting.
    pub fn is_alone(&self) -> bool {
        let seen = self.alone.load(SeqCst);
        seen > 0 && u128::from(self.time(Instant::now()).saturating_sub(seen)) < self.patience().as_millis() * 5 / 2
    }

    /// Has every cooler freed by a thread that does nothing else, and waits that long for it. For the watchdog, and for whoever has to be
    /// done in a moment while the thread that usually asks is stuck. True if all of them have confirmed.
    pub fn rescue(&self, time: Duration) -> bool {
        let start = Instant::now();
        self.until.fetch_max(self.time(start + time), SeqCst);
        let mine = self.asked.fetch_add(1, SeqCst) + 1;
        self.rescuers.iter().for_each(wake);
        while self.answered.load(SeqCst) < mine {
            if start.elapsed() >= time {
                return false;
            }
            thread::sleep(ms(2));
        }
        self.went_well.load(SeqCst) >= mine
    }

    /// One look at everybody.
    pub fn look(&self) {
        // Nobody is left out, so that the time of the others goes on as well.
        let all = self.loops.iter().chain([&self.keeper, &self.care]);
        let silent = all.map(Pulse::look).fold(0, u32::max);
        let patience = if self.debt.is_open() { URGENT } else { CALM };
        if self.startup.look() >= CALM || silent >= patience {
            self.alarm();
        }
    }

    /// Right before the first command that may put a cooler in software mode.
    pub fn takes(&self) {
        self.control.fetch_add(1, SeqCst);
        self.debt.raise();
    }
    /// For each `takes`, once the last command has been sent.
    pub fn lets_go(&self) {
        self.control.fetch_sub(1, SeqCst);
    }
    pub fn controls_any(&self) -> bool {
        self.control.load(SeqCst) > 0
    }

    pub fn is_ending(&self) -> bool {
        self.ending.load(SeqCst)
    }

    /// Something that must not fail has failed. Hands the cooler back if it may depend on noCUE, and ends the process. Windows starts
    /// another one.
    pub fn alarm(&self) {
        if self.ending.swap(true, SeqCst) {
            return;
        }
        wake(&self.reporter);
        if self.debt.is_open() {
            let start = Instant::now();
            // Nothing forces anybody to hurry: as long as a cooler has not confirmed that it looks after itself, every other end is worse. Each
            // time whoever is not stuck takes it.
            while !self.rescue(self.patience() + RESCUE) && start.elapsed() < self.patience() * 10 {}
        }
        self.finished.store(true, SeqCst);
        (self.terminate)();
    }

    /// Ends the process because a thread is stuck in something that could still take effect. Everything else has been done.
    pub fn end_now(&self) {
        if !self.ending.swap(true, SeqCst) {
            wake(&self.reporter);
            self.finished.store(true, SeqCst);
            (self.terminate)();
        }
    }

    /// Windows may end the process as soon as the handler for a closed console returns. An alarm alone does not mean that the rescue has been
    /// tried.
    pub fn wait_if_ending(&self, time: Duration) -> bool {
        if !self.is_ending() {
            return false;
        }
        let start = Instant::now();
        while !self.finished.load(SeqCst) && start.elapsed() < time {
            thread::sleep(ms(2));
        }
        true
    }

    /// The program ends by itself.
    pub fn finish(&self) {
        self.done.store(true, SeqCst);
        self.rescuers.iter().for_each(wake);
        wake(&self.reporter);
    }
}

fn wake(thread: &OnceLock<Thread>) {
    if let Some(thread) = thread.get() {
        thread.unpark();
    }
}
