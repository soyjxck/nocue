// SPDX-License-Identifier: GPL-3.0-or-later
//! Random stories about one or two coolers and everything that can go wrong around them. The supervisor, the guard, the cooling loop, the
//! driver and the controller are the real ones. What is checked is not what the code intends, but what the coolers are left with:
//!
//! 1. no duty write ever asks for a pump below 50%;
//! 2. when `halt` reports success, every cooler that this process has ever seen is in onboard mode and stays there, or an iCUE that is alive
//!    talks to it;
//! 3. when `halt` reports a failure or the process ends itself, the same is true, except for a cooler that heard nothing during the last
//!    second: it does not matter whether anybody heard its answers;
//! 4. a cooler that iCUE has controlled for two seconds gets nothing from noCUE, not even a question;
//! 5. no cooler that can be reached is ever left in software mode for long with nobody talking to it, whoever left it that way, whether iCUE
//!    is running or not, and whether noCUE believes that the PC is asleep or not;
//! 6. once nothing is wrong any more, noCUE (restarted by Windows if need be) controls every cooler again within a few seconds;
//! 7. a cooler that is too hot runs at full speed for as long as noCUE controls it;
//! 8. a cooler of a model that nobody has tried, and whose owner has not said yes, gets nothing at all, whatever happens. Rules 2, 3, 5 and 6 do
//!    not hold for it.
use super::{
    stack::{duties, fleet},
    *,
};
use nocue_cooler::fake;
use nocue_core::hid::{HidConnection, HidInfo, HidSystem};
use std::sync::RwLock;

/// Each about as much shorter than in real life as iCUE's questions follow each other faster here.
const PATIENCE: Patience = Patience { short: ms(350), doubtful: ms(500), usual: ms(900) };
/// iCUE's questions.
const PERIOD: Duration = ms(40);
/// The longest that a cooler may be left alone: a look every 30 seconds with a clock that runs ten times as fast, and two polls.
const TOO_LONG: Duration = ms(8000);

struct Dice(u64);
impl Dice {
    fn roll(&mut self, below: u64) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % below
    }
    fn time(&mut self, from: u64, to: u64) -> Duration {
        ms(from + self.roll(to - from))
    }
}

/// What is wrong with one cooler, and until when.
#[derive(Clone, Copy)]
struct Trouble {
    gone: Instant,
    /// Counts unplugging. A handle from before is dead.
    plug: u64,
    /// Acknowledges a change of mode and does nothing.
    ignores: Instant,
}

struct Faults {
    each: [Trouble; 2],
    mute: Instant,
    hang: Instant,
    /// Every handle opened before the second time is stuck until the first. New ones work.
    old_handles: (Instant, Instant),
}

/// Everything that outlives a process.
struct World {
    rig: fake::Rig,
    coolers: Vec<Arc<fake::Controller>>,
    /// Whether noCUE may do anything about it.
    is_allowed: [bool; 2],
    faults: Mutex<Faults>,
    icue: AtomicBool,
    icue_hangs: AtomicBool,
    /// Since when iCUE has talked to each cooler without a break, and when it did last. The same for noCUE.
    talks: Mutex<[[(Instant, Instant); 2]; 2]>,
    /// Since when each cooler has been too hot.
    hot: Mutex<[Option<Instant>; 2]>,
    /// How long it takes to find out which processes there are.
    slow_list: Mutex<Duration>,
    /// A process of noCUE runs.
    lives: AtomicBool,
    wrong: Mutex<Vec<String>>,
    story: Mutex<Vec<String>>,
    begin: Instant,
}
const ICUE: usize = 0;
const NOCUE: usize = 1;

impl World {
    fn note(&self, text: impl Into<String>) {
        lock(&self.story).push(format!("{:6} {}", self.begin.elapsed().as_millis(), text.into()));
    }
    fn wrong(&self, text: impl Into<String>) {
        let text = text.into();
        self.note(format!("WRONG: {text}"));
        lock(&self.wrong).push(text);
    }
    fn index(&self, info: &HidInfo) -> usize {
        self.coolers.iter().position(|c| c.info.path == info.path).unwrap()
    }
    fn is_gone(&self, cooler: usize) -> bool {
        lock(&self.faults).each[cooler].gone > Instant::now()
    }
    /// Whether whoever tried for that long could have told it something all the time, even if it was not able to answer.
    fn hears(&self, cooler: usize, time: Duration) -> bool {
        let f = lock(&self.faults);
        let begin = Instant::now() - time;
        f.each[cooler].gone < begin && f.each[cooler].ignores < begin && f.hang < begin
    }
    /// The same, and it could have answered.
    fn is_reachable(&self, cooler: usize, time: Duration) -> bool {
        self.hears(cooler, time) && lock(&self.faults).mute < Instant::now() - time
    }
    fn is_onboard(&self, cooler: usize) -> bool {
        self.coolers[cooler].mode() == 1
    }
    /// Those that noCUE may do something about.
    fn ours(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.coolers.len()).filter(|cooler| self.is_allowed[*cooler])
    }
    fn modes(&self) -> String {
        self.coolers.iter().map(|c| c.mode().to_string()).collect::<Vec<_>>().join("/")
    }
    fn talk(&self, who: usize, cooler: usize) {
        let mut talks = lock(&self.talks);
        let (since, last) = &mut talks[who][cooler];
        let now = Instant::now();
        if now.duration_since(*last) > PERIOD * 6 {
            *since = now;
        }
        *last = now;
    }
    /// For how long iCUE has controlled it by now.
    fn is_icues(&self, cooler: usize) -> Option<Duration> {
        let (since, last) = lock(&self.talks)[ICUE][cooler];
        let is_there = self.icue.load(SeqCst) && !self.icue_hangs.load(SeqCst);
        (is_there && last.elapsed() < PERIOD * 6).then(|| since.elapsed())
    }
}

struct Process {
    world: Arc<World>,
    dead: RwLock<bool>,
    /// The coolers it has seen.
    seen: [AtomicBool; 2],
}

impl Process {
    fn has_seen(&self, cooler: usize) -> bool {
        self.seen[cooler].load(SeqCst)
    }
}

struct Usb(Arc<Process>);
impl HidSystem for Usb {
    fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
        if *self.0.dead.read().unwrap() {
            return Err(DeviceError::lost("Dead."));
        }
        let world = &self.0.world;
        let found: Vec<_> = world.rig.hid.enumerate(vendor)?.into_iter().filter(|i| !world.is_gone(world.index(i))).collect();
        for info in &found {
            self.0.seen[world.index(info)].store(true, SeqCst);
        }
        Ok(found)
    }
    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        let world = &self.0.world;
        let cooler = world.index(info);
        if world.is_gone(cooler) || *self.0.dead.read().unwrap() {
            return Err(DeviceError::lost("Unplugged."));
        }
        let plug = lock(&world.faults).each[cooler].plug;
        Ok(Box::new(Conn { inner: world.rig.hid.open(info)?, process: self.0.clone(), cooler, plug, opened: Instant::now() }))
    }
}

struct Conn {
    inner: Box<dyn HidConnection>,
    process: Arc<Process>,
    cooler: usize,
    plug: u64,
    opened: Instant,
}
impl Conn {
    fn check(&self) -> DeviceResult<()> {
        let world = &self.process.world;
        let is_old = lock(&world.faults).each[self.cooler].plug != self.plug;
        if is_old || world.is_gone(self.cooler) { Err(DeviceError::lost("Unplugged.")) } else { Ok(()) }
    }
}
impl HidConnection for Conn {
    fn info(&self) -> &HidInfo {
        self.inner.info()
    }
    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        let world = &self.process.world;
        // What counts is who had it when noCUE decided to send something.
        let icue = world.is_icues(self.cooler).filter(|time| *time > SECOND * 2);
        // A driver that is stuck ends for no limit and no stop.
        let hang = {
            let f = lock(&world.faults);
            if self.opened < f.old_handles.1 { f.hang.max(f.old_handles.0) } else { f.hang }
        };
        thread::sleep(hang.saturating_duration_since(Instant::now()));
        let dead = self.process.dead.read().unwrap();
        if *dead {
            return Err(DeviceError::lost("Dead."));
        }
        self.check()?;
        if !world.is_allowed[self.cooler] {
            world.wrong(format!("sends {:02x?} to cooler {} that nobody has allowed", &report[2..6], self.cooler));
        }
        if report[2] == 6 && report[3] == 1 && (report[11] != 0 || report[13] < 50) {
            world.wrong(format!("pump write {:02x?}", &report[..16]));
        }
        if let Some(time) = icue {
            world.wrong(format!("sends {:02x?} to cooler {} that iCUE has had for {time:?}", &report[2..6], self.cooler));
        }
        world.talk(NOCUE, self.cooler);
        let ignores = lock(&world.faults).each[self.cooler].ignores > Instant::now();
        world.coolers[self.cooler].ignore_mode.store(ignores, SeqCst);
        self.inner.write(report, limit)?;
        if lock(&world.faults).mute > Instant::now() {
            self.inner.discard_input()?;
        }
        Ok(())
    }
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        loop {
            self.check()?;
            match self.inner.read(report, limit) {
                Err(e) if e.fault == Fault::Timeout => {
                    limit.check()?;
                    thread::sleep(ms(1));
                }
                other => return other,
            }
        }
    }
    fn set_feature(&self, r: &[u8], l: &Limit) -> DeviceResult<()> {
        self.inner.set_feature(r, l)
    }
    fn get_feature(&self, r: &mut [u8], l: &Limit) -> DeviceResult<()> {
        self.inner.get_feature(r, l)
    }
    fn discard_input(&self) -> DeviceResult<()> {
        self.check()?;
        self.inner.discard_input()
    }
    fn close(&self) {
        self.inner.close();
    }
}

struct Processes(Arc<World>);
impl Clients for Processes {
    fn running(&self) -> Result<bool, String> {
        let answer = self.0.icue.load(SeqCst);
        let time = *lock(&self.0.slow_list);
        thread::sleep(time);
        Ok(answer)
    }
    fn stop_services(&self) -> bool {
        true
    }
    fn find_clients(&self) -> (Vec<Box<dyn Client>>, bool) {
        (vec![Box::new(Running(self.0.clone()))], true)
    }
}
struct Running(Arc<World>);
impl Client for Running {
    fn end(&self) -> bool {
        self.0.icue.store(false, SeqCst);
        true
    }
    fn is_gone(&self, _: Duration) -> bool {
        true
    }
}

/// Takes every cooler a little after its start, holds on to it, talks to it, and leaves it as it is.
fn icue(world: &World, end: &Stop, late: Duration) {
    while !end.wait(ms(20)) {
        if !world.icue.load(SeqCst) {
            continue;
        }
        end.wait(late);
        let mut handles: Vec<Option<(u64, fake::OtherProgram)>> = world.coolers.iter().map(|_| None).collect();
        while world.icue.load(SeqCst) && !end.is_requested() {
            for (i, cooler) in world.coolers.iter().enumerate() {
                let plug = lock(&world.faults).each[i].plug;
                if world.is_gone(i) || world.icue_hangs.load(SeqCst) || !world.icue.load(SeqCst) {
                    continue;
                }
                if handles[i].as_ref().is_none_or(|(old, _)| *old != plug) || world.is_onboard(i) {
                    handles[i] = Some((plug, world.rig.other_program(cooler)));
                }
                if let Some((_, handle)) = &handles[i] {
                    handle.ask();
                    world.talk(ICUE, i);
                }
            }
            end.wait(PERIOD);
        }
    }
}

/// Rules 5 and 7.
fn watch(world: &World, end: &Stop) {
    let mut since = [None; 2];
    while !end.wait(ms(25)) {
        for (i, cooler) in world.coolers.iter().enumerate() {
            let is_hot = lock(&world.hot)[i].is_some_and(|since| since.elapsed() > SECOND * 5);
            let [icue, nocue] = [ICUE, NOCUE].map(|who| lock(&world.talks)[who][i].1.elapsed());
            let is_ours = nocue < ms(1200) && icue > SECOND * 5 && world.is_reachable(i, SECOND * 5);
            // It has to be seen twice. Taking over begins with whatever was there before.
            if is_hot && is_ours && !world.is_onboard(i) && duties(cooler) != (100, 100) {
                thread::sleep(ms(200));
                if !world.is_onboard(i) && duties(cooler) != (100, 100) && !end.is_requested() {
                    world.wrong(format!("cooler {i} is too hot and runs at {:?}", duties(cooler)));
                    return;
                }
            }
        }
        for (i, since) in since.iter_mut().enumerate().filter(|(i, _)| world.ours().any(|ours| ours == *i)) {
            let quiet = lock(&world.talks).iter().map(|who| who[i].1.elapsed()).min().unwrap() > ms(1500);
            let is_left = !world.is_onboard(i) && quiet && world.is_reachable(i, Duration::ZERO) && world.lives.load(SeqCst);
            if !is_left {
                *since = None;
            } else if since.get_or_insert_with(Instant::now).elapsed() > TOO_LONG {
                world.wrong(format!("cooler {i} was left alone for {TOO_LONG:?}"));
                return;
            }
        }
    }
}

struct Service {
    process: Arc<Process>,
    host: Arc<Supervisor>,
    ended: Stop,
}
impl Service {
    fn launch(world: &Arc<World>, speed: u64, look: Duration) -> Self {
        let process = Arc::new(Process { world: world.clone(), dead: RwLock::new(false), seen: Default::default() });
        let clock = Clock::manual();
        let ended = Stop::new();
        let (time, over) = (clock.clone(), ended.clone());
        thread::spawn(move || {
            let mut last = Instant::now();
            while !over.wait(ms(5)) {
                let passed = last.elapsed().as_millis() as u64;
                last += ms(passed);
                time.advance(passed * speed);
            }
        });
        let hub = Arc::new(Hub::new(clock, Arc::<Trace>::default(), Consent::default()));
        lock(&hub.settings).usable = true;
        let me = process.clone();
        // TerminateProcess: from this moment on nothing this process does reaches the cooler.
        let guard = Guard::new(Arc::new(move || {
            let mut dead = me.dead.write().unwrap();
            if !*dead {
                *dead = true;
                let world = &me.world;
                world.lives.store(false, SeqCst);
                world.note(format!("process ends itself, modes {}", world.modes()));
                for i in world.ours() {
                    // An iCUE that was there a second ago could still have it, as far as anybody knows.
                    let icue = lock(&world.talks)[ICUE][i].1.elapsed() < ms(1200);
                    let excused = !world.hears(i, ms(1050)) || icue || !me.has_seen(i);
                    if !world.is_onboard(i) && !excused {
                        world.wrong(format!("ended itself with cooler {i} in software mode, although it could be reached"));
                    }
                }
            }
        }));
        let connector = Arc::new(world.rig.connector_for(Arc::new(Usb(process.clone()))));
        // Whatever nobody has tried needs its owner's consent, as in real life.
        connector.permit(Some(&BTreeMap::new()));
        let host = Supervisor::new(hub.clone(), guard.clone(), Arc::new(Processes(world.clone())), PATIENCE);
        world.lives.store(true, SeqCst);
        assert!(host.begin(connector.clone(), look).is_ok());
        assert!(host.start(fleet(&hub, &guard, vec![connector])).is_ok());
        Self { process, host, ended }
    }
    fn is_dead(&self) -> bool {
        *self.process.dead.read().unwrap()
    }
    /// True when the process still lives and says that all is well.
    fn halt(&self, reason: Reason) -> bool {
        let world = &self.process.world;
        let start = Instant::now();
        let ok = self.host.halt(reason);
        let took = start.elapsed();
        world.note(format!("{reason:?} -> {ok} in {} ms, dead {}, modes {}", took.as_millis(), self.is_dead(), world.modes()));
        // A watchdog that is at work at the same moment has a second for that.
        let limit = match reason {
            Reason::Suspend => ms(2100),
            Reason::Shutdown | Reason::ConsoleClose => ms(4700),
            Reason::Stop | Reason::Crash => ms(9300),
        };
        if took > limit {
            world.wrong(format!("{reason:?} took {took:?}"));
        }
        if self.is_dead() {
            return false;
        }
        if !ok {
            // It is not confirmed. That is no reason not to have tried.
            for i in world.ours() {
                let icue = lock(&world.talks)[ICUE][i].1.elapsed() < SECOND;
                if !world.is_onboard(i) && world.hears(i, ms(1300)) && self.process.has_seen(i) && !icue {
                    world.wrong(format!("{reason:?} failed and has left cooler {i} in software mode, although it could hear"));
                }
            }
            return false;
        }
        for _ in 0..15 {
            for i in world.ours() {
                if world.is_icues(i).is_none() && !world.is_onboard(i) && self.process.has_seen(i) {
                    world.wrong(format!("{reason:?} reported success, but cooler {i} is in software mode"));
                    return true;
                }
            }
            thread::sleep(ms(10));
        }
        true
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        *self.process.dead.write().unwrap() = true;
        self.process.world.lives.store(false, SeqCst);
        self.host.done.request();
        self.host.finish();
        self.ended.request();
    }
}

fn story(seed: u64) -> (Vec<String>, Vec<String>, u32) {
    let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let past = Instant::now() - SECOND * 5;
    let rig = fake::Rig::new();
    let mut coolers = vec![rig.controller.clone()];
    let mut is_allowed = [true; 2];
    if dice.roll(2) == 0 {
        is_allowed[1] = dice.roll(4) > 0;
        let second = fake::Controller::new(if is_allowed[1] { 0x0c32 } else { 0x0c1c }, "SECOND");
        lock(&rig.hid.controllers).push(second.clone());
        coolers.push(second);
    }
    for cooler in &coolers {
        cooler.temp(300);
        // How a dead iCUE or noCUE leaves it.
        if dice.roll(2) == 0 {
            cooler.mode.store(2, SeqCst);
        }
    }
    let count = coolers.len() as u64;
    let world = Arc::new(World {
        rig,
        coolers,
        is_allowed,
        faults: Mutex::new(Faults {
            each: [Trouble { gone: past, plug: 0, ignores: past }; 2],
            mute: past,
            hang: past,
            old_handles: (past, past),
        }),
        icue: false.into(),
        icue_hangs: false.into(),
        talks: Mutex::new([[(past, past); 2]; 2]),
        hot: Mutex::default(),
        slow_list: Mutex::default(),
        lives: false.into(),
        wrong: Mutex::default(),
        story: Mutex::default(),
        begin: Instant::now(),
    });
    let over = Stop::new();
    let late = dice.time(0, 1500);
    let (other, end) = (world.clone(), over.clone());
    let icue = thread::spawn(move || icue(&other, &end, late));
    let (other, end) = (world.clone(), over.clone());
    let watcher = thread::spawn(move || watch(&other, &end));
    // Some of them are not back yet when noCUE starts.
    for i in 0..count as usize {
        if dice.roll(4) == 0 {
            lock(&world.faults).each[i].gone = Instant::now() + dice.time(50, 1500);
        }
    }
    if dice.roll(4) == 0 {
        world.icue.store(true, SeqCst);
        world.icue_hangs.store(dice.roll(3) == 0, SeqCst);
    }

    let speed = [8, 12][dice.roll(2) as usize];
    let look = [ms(120), ms(500)][dice.roll(2) as usize];
    let launch = |world: &Arc<World>| Service::launch(world, speed, look);
    world.note(format!("{count} coolers, modes {}, iCUE {}, looks every {look:?}", world.modes(), world.icue.load(SeqCst)));
    let mut service = launch(&world);
    let mut restarts = 0;
    let mut asleep = false;
    let mut quiet = false;
    for _ in 0..4 + dice.roll(5) {
        thread::sleep(dice.time(20, 1300));
        if service.is_dead() {
            thread::sleep(SECOND);
            restarts += 1;
            world.note("Windows starts it again");
            service = launch(&world);
            asleep = false;
        }
        let cooler = dice.roll(count) as usize;
        match dice.roll(23) {
            0 | 1 if !world.icue.load(SeqCst) => {
                let hangs = dice.roll(4) == 0;
                world.note(format!("iCUE starts, or somebody with its name that does nothing: {hangs}"));
                world.icue_hangs.store(hangs, SeqCst);
                world.icue.store(true, SeqCst);
            }
            0..=2 => {
                world.note("iCUE is gone");
                world.icue.store(false, SeqCst);
            }
            3 | 4 => {
                let time = dice.time(50, 1500);
                let reset = dice.roll(2) == 0;
                world.note(format!("cooler {cooler} away for {time:?}, comes back reset {reset}"));
                let mut f = lock(&world.faults);
                f.each[cooler].gone = Instant::now() + time;
                f.each[cooler].plug += 1;
                drop(f);
                if reset {
                    world.coolers[cooler].mode.store(1, SeqCst);
                }
            }
            5 => {
                let time = dice.time(50, 1500);
                world.note(format!("no replies for {time:?}"));
                lock(&world.faults).mute = Instant::now() + time;
            }
            6 | 7 => {
                let time = dice.time(50, if look < ms(200) { 5000 } else { 1500 });
                world.note(format!("driver stuck for {time:?}"));
                lock(&world.faults).hang = Instant::now() + time;
            }
            8 => {
                let time = dice.time(50, 900);
                world.note(format!("another program holds the shared mutex for {time:?}"));
                let world = world.clone();
                thread::spawn(move || world.rig.hold_mutex(time));
            }
            9 => {
                world.note(format!("cooler {cooler} falls back to onboard mode by itself"));
                world.coolers[cooler].mode.store(1, SeqCst);
            }
            10 | 11 => {
                world.note("the user presses Close iCUE");
                let (host, world) = (service.host.clone(), world.clone());
                thread::spawn(move || {
                    let ok = host.close_icue();
                    world.note(format!("Close iCUE -> {ok}"));
                });
            }
            12 | 13 => {
                let time = dice.time(500, if look < ms(200) { 6000 } else { 1500 });
                world.note(format!("the open handles are stuck for {time:?}, new ones work"));
                lock(&world.faults).old_handles = (Instant::now() + time, Instant::now());
            }
            14 | 15 => {
                let time = dice.time(100, 4000);
                world.note(format!("cooler {cooler} ignores every change of mode for {time:?}"));
                lock(&world.faults).each[cooler].ignores = Instant::now() + time;
            }
            16 => {
                world.note(format!("somebody came and went and has left cooler {cooler} frozen"));
                world.coolers[cooler].mode.store(2, SeqCst);
            }
            18 => {
                let is_hot = dice.roll(3) > 0;
                world.note(format!("cooler {cooler} is too hot: {is_hot}"));
                world.coolers[cooler].temp(if is_hot { 590 } else { 300 });
                lock(&world.hot)[cooler] = is_hot.then(Instant::now);
            }
            19 => {
                let time = if dice.roll(2) == 0 { dice.time(50, 900) } else { Duration::ZERO };
                world.note(format!("the list of processes takes {time:?}"));
                *lock(&world.slow_list) = time;
            }
            17 if world.icue.load(SeqCst) => {
                world.note("iCUE hangs");
                world.icue_hangs.store(true, SeqCst);
            }
            _ if asleep => {
                if quiet && !world.icue.load(SeqCst) {
                    for i in world.ours() {
                        if !world.is_onboard(i) && service.process.has_seen(i) {
                            world.wrong(format!("cooler {i} in software mode while asleep"));
                        }
                    }
                }
                world.note("wakes up");
                service.host.resume();
                asleep = false;
            }
            _ => {
                quiet = service.halt(Reason::Suspend);
                asleep = !service.is_dead();
                continue;
            }
        }
        // Whatever happens to a cooler while the PC sleeps spoils the comparison.
        quiet = false;
    }

    // Nothing is wrong any more.
    for (i, cooler) in world.coolers.iter().enumerate() {
        cooler.temp(300);
        lock(&world.hot)[i] = None;
    }
    *lock(&world.slow_list) = Duration::ZERO;
    let wait = {
        let f = lock(&world.faults);
        let each = f.each.iter().map(|c| c.gone.max(c.ignores)).max().unwrap();
        each.max(f.mute).max(f.hang).max(f.old_handles.0).saturating_duration_since(Instant::now())
    };
    thread::sleep(wait + ms(50));
    if asleep && !service.is_dead() {
        service.host.resume();
    }
    let ending = dice.roll(4);
    world.icue.store(ending < 2, SeqCst);
    world.icue_hangs.store(ending == 1, SeqCst);
    world.note(match ending {
        0 => "all is well again, and iCUE controls the coolers",
        1 => "all is well again, and there is somebody called iCUE who does nothing",
        _ => "all is well again, and there is no iCUE",
    });
    let start = Instant::now();
    let is_right = |s: &Service| {
        if s.is_dead() {
            return false;
        }
        let state = s.host.hub.capture();
        let mut coolers = world.ours();
        match ending {
            0 => {
                // One that has only just ended is not the one that starts now.
                let is_new = |time: Duration| time > ms(1500) && time < start.elapsed() + ms(100) || start.elapsed() > ms(4000);
                state.cooling == CoolingStatus::Blocked && coolers.all(|i| world.is_icues(i).is_some_and(is_new))
            }
            1 => state.cooling == CoolingStatus::Blocked && coolers.all(|i| world.is_onboard(i)),
            _ => {
                let normal = state.devices.iter().filter(|d| d.cooling == Some(CoolingStatus::Normal)).count();
                let waiting = state.devices.iter().filter(|d| d.needs_consent).count();
                let ours = world.ours().count();
                (normal, waiting) == (ours, count as usize - ours) && coolers.all(|i| !world.is_onboard(i))
            }
        }
    };
    while !is_right(&service) {
        if service.is_dead() {
            thread::sleep(SECOND);
            restarts += 1;
            world.note("Windows starts it again");
            service = launch(&world);
        }
        if start.elapsed() > SECOND * 15 {
            world.wrong(format!("not right after 15 s: {:?}, modes {}", service.host.hub.capture(), world.modes()));
            break;
        }
        thread::sleep(ms(20));
    }
    world.note(format!("everything as it should be after {:?}", start.elapsed()));
    let reason = [Reason::Stop, Reason::Shutdown, Reason::ConsoleClose][dice.roll(3) as usize];
    let both = dice.roll(3) == 0;
    let other = service.host.clone();
    let sleep = both.then(|| thread::spawn(move || other.halt(Reason::Suspend)));
    let stopped = service.halt(reason);
    if let Some(t) = sleep {
        t.join().unwrap();
    }
    if !stopped && !service.is_dead() {
        world.wrong("the last stop failed without a reason");
    }
    if ending == 0 && world.ours().any(|i| world.is_icues(i).is_none()) {
        world.wrong("iCUE lost a cooler because noCUE stopped");
    }
    drop(service);
    over.request();
    icue.join().unwrap();
    watcher.join().unwrap();
    let (wrong, story) = (lock(&world.wrong).clone(), lock(&world.story).clone());
    (wrong, story, restarts)
}

/// About half a minute. `STORIES=480 LANES=60 FIRST=1000` for more of them, and others.
#[test]
#[ignore = "takes a while: cargo test -p nocue-host stories -- --ignored"]
fn random_stories_leave_every_cooler_safe() {
    let number = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let (first, count, lanes) = (number("FIRST", 1), number("STORIES", 60), number("LANES", 60));
    let next = AtomicUsize::new(0);
    let failed = Mutex::new(Vec::new());
    let restarts = AtomicUsize::new(0);
    let start = Instant::now();
    thread::scope(|scope| {
        for _ in 0..lanes {
            scope.spawn(|| {
                loop {
                    let n = next.fetch_add(1, SeqCst) as u64;
                    if n >= count {
                        return;
                    }
                    let (wrong, story, again) = story(first + n);
                    restarts.fetch_add(again as usize, SeqCst);
                    if !wrong.is_empty() {
                        lock(&failed).push((first + n, wrong, story));
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    println!("{count} stories in {:?}, {} restarts, {} with something wrong", start.elapsed(), restarts.load(SeqCst), failed.len());
    for (seed, wrong, story) in failed.iter().take(12) {
        println!("--- seed {seed}: {wrong:#?}\n{}", story.join("\n"));
    }
    let mut kinds = std::collections::BTreeMap::<String, usize>::new();
    for (_, wrong, _) in &failed {
        for w in wrong {
            *kinds.entry(w.chars().take(45).collect()).or_default() += 1;
        }
    }
    println!("{kinds:#?}");
    assert!(failed.is_empty());
}
