// SPDX-License-Identifier: GPL-3.0-or-later
//! Decides who controls the cooler: noCUE, iCUE, or the cooler itself.
use std::{
    sync::{
        Arc, Condvar, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread::{self, Thread},
    time::{Duration, Instant},
};

use crate::{
    SECOND, attempt,
    care::{Ask, Care, is_good},
    cooling::{Cooling, Fleet},
    emergency::Guard,
    lock,
    monitor::Clients,
    ms, platform, spawn,
    telemetry::Hub,
    within,
};
use nocue_core::{
    device::{CoolerRescue, Handback},
    limit::Stop,
    store::SettingsStore,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_os = "linux", allow(dead_code, reason = "every signal counts as a closed console"))]
pub(crate) enum Reason {
    Stop,
    Shutdown,
    Suspend,
    ConsoleClose,
    Crash,
}

impl Reason {
    /// How long it may take to hand the cooler back. Windows gives a program two seconds before the PC sleeps, and five before it ends it for
    /// a shutdown or a closed console. Whoever only wants noCUE to stop can wait.
    pub fn budget(self) -> Duration {
        match self {
            Self::Suspend => ms(1800),
            Self::Shutdown | Self::ConsoleClose => ms(3500),
            Self::Stop | Self::Crash => ms(8000),
        }
    }
}

/// How long a cooler has to be silent before noCUE believes that nobody controls it, although iCUE is running. iCUE asks it something every
/// second, also on a PC that is busy.
#[derive(Clone, Copy)]
pub(crate) struct Patience {
    /// When there is no time for more.
    pub short: Duration,
    /// When noCUE or a noCUE before this one may have left it alone.
    pub doubtful: Duration,
    /// When everything was all right the last time.
    pub usual: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self { short: ms(1200), doubtful: SECOND * 3, usual: SECOND * 15 }
    }
}

/// A time in which noCUE controls the coolers, until iCUE comes, the PC sleeps or the program ends.
pub(crate) struct Run {
    /// An ordinary stop still allows rollback. Once control has been yielded, even delayed
    /// calls returning from the driver must leave any rescue to the supervisor.
    pub stop: Stop,
    /// The coolers are done with, for better or worse. Lights and screens wait for that before they clean up.
    pub cleanup: Stop,
    pub event: Option<platform::Event>,
    crew: Mutex<Crew>,
    changed: Condvar,
}

/// The loops that take part in a run.
#[derive(Default)]
struct Crew {
    /// Those that may still send something.
    talking: usize,
    /// Those that have not closed their handle yet.
    present: usize,
}

impl Run {
    pub fn new() -> Self {
        Self { stop: Stop::new(), cleanup: Stop::new(), event: platform::Event::new(true), crew: Mutex::default(), changed: Condvar::new() }
    }

    pub fn cancel(&self) {
        {
            // Whoever joins at this moment comes either before this, and is waited for, or after it, and is turned away.
            let _crew = lock(&self.crew);
            self.stop.request();
        }
        if let Some(e) = &self.event {
            e.set();
        }
    }

    /// `None` when the run is over already.
    pub fn join(self: &Arc<Self>) -> Option<Member> {
        let mut crew = lock(&self.crew);
        if self.stop.is_requested() {
            return None;
        }
        crew.talking += 1;
        crew.present += 1;
        Some(Member { run: self.clone(), is_talking: true })
    }

    /// Whether no loop will send anything any more, at the latest after this time.
    pub fn is_parked(&self, time: Duration) -> bool {
        let crew = lock(&self.crew);
        self.changed.wait_timeout_while(crew, time, |crew| crew.talking > 0).unwrap_or_else(PoisonError::into_inner).0.talking == 0
    }

    /// Whether it was cancelled and nobody is left in it.
    fn is_over(&self) -> bool {
        self.stop.is_requested() && lock(&self.crew).present == 0
    }
}

/// The part of one loop in a run. Nobody waits for one that has gone, for whatever reason.
pub(crate) struct Member {
    run: Arc<Run>,
    is_talking: bool,
}

impl Member {
    fn park(&mut self) {
        if std::mem::take(&mut self.is_talking) {
            lock(&self.run.crew).talking -= 1;
            self.run.changed.notify_all();
        }
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        self.park();
        lock(&self.run.crew).present -= 1;
        self.run.changed.notify_all();
    }
}

#[derive(Default)]
struct Control {
    /// There is somebody who starts a loop for every cooler.
    ready: bool,
    /// Until all of its loops have closed their handles, also after it was cancelled.
    run: Option<Arc<Run>>,
    asleep: bool,
    exiting: bool,
    /// Grows with everything that somebody else decides. What the keeper has seen before that is old news.
    revision: u64,
    /// When to look at the coolers again although nothing has happened.
    next_look: Duration,
    /// Looks in a row that failed although nobody had a doubt before.
    failures: u8,
}

impl Control {
    fn change(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

/// The last part of the time for a handback belongs to a second thread that can do it, in case the usual one is stuck.
const RESERVE: Duration = ms(900);

pub(crate) struct Supervisor {
    pub hub: Arc<Hub>,
    pub guard: Arc<Guard>,
    pub care: Arc<Care>,
    pub done: Stop,
    pub failed: AtomicBool,
    /// Only for competing handoff requests. Cooling and state publication never wait on this lock.
    pub firmware_change: Mutex<()>,
    clients: Arc<dyn Clients>,
    patience: Patience,
    /// Held for moments only, never while anybody waits for a device.
    state: Mutex<Control>,
    /// Told when there is a new run, and when there will be no more.
    changed: Condvar,
    closing: AtomicBool,
    keeper: OnceLock<Thread>,
    /// Who has to know what the user allows.
    rescue: OnceLock<Arc<dyn CoolerRescue>>,
}

impl Supervisor {
    pub fn new(hub: Arc<Hub>, guard: Arc<Guard>, clients: Arc<dyn Clients>, patience: Patience) -> Arc<Self> {
        Arc::new(Self {
            care: Care::new(hub.clone(), guard.clone()),
            hub,
            guard,
            clients,
            patience,
            done: Stop::new(),
            failed: false.into(),
            firmware_change: Mutex::new(()),
            state: Mutex::default(),
            changed: Condvar::new(),
            closing: false.into(),
            keeper: OnceLock::new(),
            rescue: OnceLock::new(),
        })
    }

    pub fn active(&self) -> Option<Arc<Run>> {
        lock(&self.state).run.clone().filter(|run| !run.stop.is_requested() && !self.guard.is_ending())
    }

    /// A firmware handoff cannot compete with iCUE or straddle service shutdown or sleep.
    /// No locks used by cooling are held while checking processes or waiting on a peripheral.
    pub fn can_handoff(self: &Arc<Self>, run: &Arc<Run>) -> bool {
        !self.hub.blocked.load(SeqCst)
            && self.sees_client() == Some(false)
            && !self.hub.blocked.load(SeqCst)
            && self.active().is_some_and(|now| Arc::ptr_eq(&now, run))
    }

    /// Sleeps until there is a run of the wanted kind. `None` when the program ends.
    fn next_run(&self, wanted: impl Fn(&Run) -> bool) -> Option<Arc<Run>> {
        let mut state = lock(&self.state);
        while !self.done.is_requested() {
            if let Some(run) = state.run.as_ref().filter(|run| wanted(run)) {
                return Some(run.clone());
            }
            // Whoever changes something here says so. The time is only a safety net.
            state = self.changed.wait_timeout(state, ms(2000)).unwrap_or_else(PoisonError::into_inner).0;
        }
        None
    }

    fn end_loops(&self) {
        self.done.request();
        // Whoever has just looked and found nothing holds this lock until it sleeps, and is woken after that.
        drop(lock(&self.state));
        self.changed.notify_all();
        self.nudge();
    }

    /// Everything that sees to it that no cooler is left alone. From here on nobody needs a disk, a network or the rest of noCUE for that.
    /// The watchdog looks after everybody every `look`.
    pub fn begin(self: &Arc<Self>, rescue: Arc<dyn CoolerRescue>, look: Duration) -> Result<(), String> {
        self.start_guard(rescue.clone(), look)?;
        let _ = self.rescue.set(rescue.clone());
        self.care.start(rescue)?;
        // From now on he is waited for, even if his thread never gets its turn.
        self.guard.keeper.beat();
        let host = self.clone();
        let keeper = spawn("keeper", move || {
            let ended = attempt(|| {
                platform::priority();
                while !host.done.is_requested() {
                    host.poll();
                    thread::park_timeout(SECOND);
                }
            });
            if ended.is_none() {
                host.guard.alarm();
            }
        })?;
        let _ = self.keeper.set(keeper.thread().clone());
        Ok(())
    }

    pub fn start_guard(self: &Arc<Self>, rescue: Arc<dyn CoolerRescue>, look: Duration) -> Result<(), String> {
        self.guard.startup.beat();
        let host = self.clone();
        self.guard.start(rescue, look, self.patience.short, move || {
            // Not on the watchdog's own thread: a lock that nobody gives back must not keep it from the rescue.
            if let Some(run) = lock(&host.state).run.clone() {
                run.cancel();
            }
            host.hub.log.event("A safety check found noCUE stuck, or something failed. Handing the cooler back and ending the process.");
        })
    }

    /// Shows everybody the settings as they are now, after every change and now and then in case one was missed.
    pub fn refresh(&self, store: &dyn SettingsStore) {
        self.hub.refresh(store);
        if let Some(rescue) = self.rescue.get() {
            rescue.permit(self.hub.consent.known().as_ref());
        }
    }

    /// Lets the keeper have a look at once.
    fn nudge(&self) {
        if let Some(keeper) = self.keeper.get() {
            keeper.unpark();
        }
    }

    /// From now on noCUE controls every cooler whenever iCUE does not run.
    pub fn start(self: &Arc<Self>, mut fleet: Fleet) -> Result<(), String> {
        let host = self.clone();
        spawn("find coolers", move || {
            while let Some(run) = host.next_run(|run| host.goes_on(run)) {
                // Windows may get stuck in this. Then there are no new ones, and those that are there have loops of their own.
                for cooling in attempt(|| fleet.newcomers()).unwrap_or_default() {
                    host.control(cooling);
                }
                run.stop.wait(ms(1500));
            }
        })?;
        lock(&self.state).ready = true;
        self.guard.startup.park();
        self.nudge();
        Ok(())
    }

    fn goes_on(&self, run: &Run) -> bool {
        !run.stop.is_requested() && !self.guard.is_ending()
    }

    /// One cooler, for as long as noCUE runs, also while it is gone.
    pub fn control(self: &Arc<Self>, mut cooling: Cooling) {
        let host = self.clone();
        let started = spawn("cooling", move || {
            let ended = attempt(|| {
                platform::priority();
                while let Some(run) = host.next_run(|run| host.goes_on(run)) {
                    host.cool(&mut cooling, &run);
                    host.nudge();
                }
            });
            if ended.is_none() {
                host.guard.alarm();
            }
        });
        if let Err(e) = started {
            self.hub.log.problem(&format!("A cooler stays in its own mode, because Windows has no thread for it. {e}"));
        }
    }

    fn cool(&self, cooling: &mut Cooling, run: &Arc<Run>) {
        let Some(mut member) = run.join() else { return };
        let Some(pulse) = self.guard.loops.get(cooling.number) else { return };
        while self.goes_on(run) {
            let start = Instant::now();
            pulse.beat();
            cooling.tick(&run.stop);
            run.stop.wait(SECOND.saturating_sub(start.elapsed()));
        }
        if self.guard.is_ending() {
            // This handle works, and opening another one may be just what does not. But iCUE could have the cooler by now, unless somebody has
            // just looked.
            if self.guard.is_alone() {
                cooling.release();
            }
            return;
        }
        cooling.release_for_run(&run.stop);
        member.park();
        // Closing the handle is still covered by the watchdog, because it could get stuck in the driver.
        cooling.parked();
        pulse.park();
    }

    pub fn worker(
        self: &Arc<Self>,
        name: &'static str,
        mut work: impl FnMut(&Arc<Run>) + Send + 'static,
    ) -> Result<thread::JoinHandle<()>, String> {
        let supervisor = self.clone();
        spawn(name, move || {
            while let Some(run) = supervisor.next_run(|run| supervisor.goes_on(run)) {
                if attempt(|| work(&run)).is_none() {
                    supervisor.hub.log.problem(&format!("{name} worker failed. Retrying."));
                    run.stop.wait(SECOND);
                }
            }
        })
    }

    /// Once a second: sees who is there, and that somebody looks after every cooler.
    pub fn poll(&self) {
        self.guard.keeper.beat();
        if self.hub.is_suspicious.swap(false, SeqCst) {
            self.clients.forget();
        }
        let revision = lock(&self.state).revision;
        let since = Instant::now();
        let client = self.clients.running().unwrap_or_else(|_| {
            self.hub.log.problem("Could not check whether iCUE is running.");
            // When in doubt, stay out of its way.
            true
        });
        self.guard.saw_icue(since, Some(client));
        let now = self.hub.clock.now();
        let debt = &self.guard.debt;

        let mut state = lock(&self.state);
        if state.exiting || self.guard.is_ending() {
            return;
        }
        if state.run.as_ref().is_some_and(|run| run.is_over()) {
            state.run = None;
        }
        if state.revision != revision {
            // The PC has gone to sleep or woken up since, and iCUE may be there by now.
            drop(state);
            self.nudge();
            return;
        }
        let was = self.hub.blocked.swap(client, SeqCst);
        if client && !was {
            self.hub.log.event("Cooling Blocked. Close iCUE to let noCUE control the cooler.");
            // It takes a while to start.
            state.next_look = now + SECOND * 30;
        } else if was && !client {
            // Whatever it controlled is frozen now, also what is not there at the moment.
            self.doubt();
            self.hub.log.event("iCUE exited. Checking cooler control.");
        }
        let active = state.run.clone().filter(|run| !run.stop.is_requested());
        let is_due = now >= state.next_look;
        match active {
            Some(run) if client => {
                run.stop.yield_control();
                drop(state);
                self.doubt();
                self.hand_back(Some(&run), Ask::Silent(self.patience.short), Instant::now() + SECOND * 3);
            }
            Some(_) if is_due => {
                drop(state);
                let result = self.care.look(Ask::Others, || false);
                // Seconds matter only if something is wrong.
                self.look_again(now + if is_good(result) { SECOND * 10 } else { SECOND });
            }
            Some(_) => {}
            None if !client && !state.asleep && state.ready && state.run.is_none() => {
                *lock(&self.hub.external) = Default::default();
                state.run = Some(Arc::new(Run::new()));
                state.next_look = now;
                self.changed.notify_all();
            }
            // Nobody here controls the cooler, for whatever reason. Then somebody else has to, or the cooler itself.
            None if debt.is_open() || is_due => {
                drop(state);
                let patience = if debt.is_open() { self.patience.doubtful } else { self.patience.usual };
                let ask = if client { Ask::Silent(patience) } else { Ask::All };
                self.weigh(self.care.look(ask, || false), now);
            }
            None => {}
        }
    }

    fn look_again(&self, at: Duration) {
        lock(&self.state).next_look = at;
    }

    /// A cooler that drops out for a second while iCUE has it is iCUE's business. One that cannot be confirmed for longer is everybody's.
    fn weigh(&self, result: Handback, now: Duration) {
        let mut state = lock(&self.state);
        match result {
            Handback::Failed => {
                state.failures = state.failures.saturating_add(1);
                if state.failures == 3 {
                    self.guard.debt.raise();
                }
            }
            Handback::Listening => {}
            Handback::Done { .. } | Handback::Controlled | Handback::NoCooler => {
                state.failures = 0;
                state.next_look = now + SECOND * 10;
            }
        }
    }

    #[cfg(any(windows, test))]
    pub fn resume(&self) {
        {
            let mut state = lock(&self.state);
            state.asleep = false;
            state.change();
        }
        self.clients.forget();
        self.guard.saw_icue(Instant::now(), None);
        self.hub.log.event("Resume. Checking iCUE before reopening hardware.");
        self.nudge();
    }

    /// What anybody has seen or heard before this moment is not good enough, and a cooler that is missing now cannot confirm anything. What a
    /// loop says to its cooler after it does count: that is how its owner wants it to run without noCUE.
    fn doubt(&self) {
        self.care.distrust();
        self.guard.debt.raise();
    }

    /// Ends the run, if there is one, and sees to it that every cooler confirms its own mode. True if they all did. Comes after `doubt`, and
    /// an ordinary stop must wait for that. On a yield the loops cannot issue any final commands.
    fn hand_back(&self, run: Option<&Run>, ask: Ask, until: Instant) -> bool {
        let debt = &self.guard.debt;
        // A loop that has not come to rest by then is stuck in the driver.
        let stuck = until.min(Instant::now() + SECOND * 3);
        let ok = loop {
            let doubts = debt.current();
            let is_parked = run.is_none_or(|run| {
                run.cancel();
                run.is_parked(ms(650).min(stuck.saturating_duration_since(Instant::now())))
            });
            // Only for those that need no listening. That takes time, and somebody may be there after all.
            let has_reserve = ask == Ask::All;
            let usual = if has_reserve { until.checked_sub(RESERVE).unwrap_or(until) } else { until };
            let mut ok = is_good(self.care.settle(ask, usual));
            if !ok && has_reserve {
                ok = self.guard.rescue(until.saturating_duration_since(Instant::now()));
                if ok {
                    debt.settle(doubts);
                }
            }
            // Somebody else may have found a new reason to ask meanwhile.
            let is_last = debt.current() == doubts;
            if is_parked && (ok && is_last || Instant::now() >= until) {
                break ok && is_last;
            }
            if let Some(run) = run.filter(|_| !is_parked) {
                run.stop.yield_control();
                // Whatever the loop is in the middle of could still take effect. But the cooler does not have to wait for it to be safe until
                // then.
                debt.raise();
                if Instant::now() >= stuck {
                    break false;
                }
            }
            if !ok {
                // Whoever asks the coolers may be stuck, and then the answer comes at once.
                thread::sleep(ms(20));
            }
        };
        if let Some(run) = run {
            run.cleanup.request();
        }
        if ok {
            self.look_again(self.hub.clock.now() + SECOND * 30);
        }
        ok
    }

    /// Whether iCUE runs, for whoever has no time to wait for long. `None` if nobody can say.
    fn sees_client(self: &Arc<Self>) -> Option<bool> {
        let host = self.clone();
        // Nothing that is only remembered is good enough on the way out.
        self.clients.forget();
        within(ms(400), "process list", move || host.clients.running())?.ok()
    }

    pub fn halt(self: &Arc<Self>, reason: Reason) -> bool {
        let until = Instant::now() + reason.budget();
        if self.guard.wait_if_ending(reason.budget()) {
            return false;
        }
        let is_final = reason != Reason::Suspend;
        let run = {
            let mut state = lock(&self.state);
            if state.exiting {
                drop(state);
                // Somebody else is at it already.
                return self.done.wait(until.saturating_duration_since(Instant::now())) && !self.failed.load(SeqCst);
            }
            state.exiting = is_final;
            state.asleep = true;
            state.change();
            state.run.clone()
        };
        let was_active = run.as_ref().is_some_and(|run| !run.stop.is_requested());
        self.doubt();
        // Before anything that could take long: the loop hands its cooler back by itself.
        if let Some(run) = &run {
            run.cancel();
        }
        self.hub.log.event(&format!("Stopping hardware - {reason:?}."));
        // iCUE can have gone between the last poll and this. If noCUE has the cooler, it does not matter.
        let ask = if was_active || self.sees_client() == Some(false) {
            Ask::All
        } else if matches!(reason, Reason::Stop | Reason::Crash) {
            // iCUE should have the cooler. But it could have ended and started again since anybody has heard it, or it hangs.
            Ask::Silent(self.patience.doubtful)
        } else {
            Ask::Silent(self.patience.short)
        };
        let ok = self.hand_back(run.as_deref(), ask, until);
        // A sleep that went wrong is history once a stop goes right.
        self.failed.store(!ok, SeqCst);
        self.hub.log.event(if ok {
            "Every cooler is in onboard mode now, or another program controls it."
        } else {
            "A cooler did not confirm onboard mode in time."
        });
        if is_final {
            if run.is_some_and(|run| !run.is_parked(Duration::ZERO)) {
                self.guard.end_now();
            }
            if ok && ask == Ask::All {
                // Keep an unplugged cooler from being treated as missing on the next boot. A stuck registry
                // must never extend the shutdown deadline or delay an actual handback.
                let hub = self.hub.clone();
                let time = ms(150).min(until.saturating_duration_since(Instant::now()));
                let _ = within(time, "coolers returned", move || hub.consent.finish(&*hub.log));
            }
            self.end_loops();
        }
        ok
    }

    pub fn close_icue(&self) -> bool {
        if self.closing.swap(true, SeqCst) {
            return false;
        }
        let result = attempt(|| self.close_verified()).unwrap_or(false);
        self.closing.store(false, SeqCst);
        result
    }

    fn close_verified(&self) -> bool {
        let is_possible = |state: &Control| !state.exiting && !state.asleep && !self.guard.is_ending();
        if !is_possible(&lock(&self.state)) || !self.hub.blocked.load(SeqCst) {
            return false;
        }
        // Both take a while. Nobody has to wait for them.
        let services = self.clients.stop_services();
        let (clients, is_all) = self.clients.find_clients();
        let is_ended = {
            // A stop or a sleep comes either before this moment or after it, and then knows that the cooler is nobody's.
            let mut state = lock(&self.state);
            if !is_possible(&state) {
                return false;
            }
            state.change();
            self.guard.debt.raise();
            // Every one of them, also after one that refuses.
            clients.iter().filter(|client| !client.end()).count() == 0
        };
        self.care.distrust();
        let start = Instant::now();
        let is_gone = clients.iter().all(|client| client.is_gone(ms(400).saturating_sub(start.elapsed())));
        // The keeper takes the cooler over. Or if one of them is still there, it listens whether that one controls it.
        self.nudge();
        while self.hub.blocked.load(SeqCst) {
            if start.elapsed() >= SECOND * 3 || self.guard.is_ending() {
                return false;
            }
            thread::sleep(ms(10));
        }
        services && is_all && is_ended && is_gone
    }

    /// The program ends. Nobody watches any more.
    pub fn finish(&self) {
        self.guard.finish();
        self.care.finish();
    }
}
