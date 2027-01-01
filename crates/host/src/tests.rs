// SPDX-License-Identifier: GPL-3.0-or-later
//! No real connectors, process enumeration, services, hardware handles or termination.
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    SECOND, attempt,
    care::Ask,
    consent::Consent,
    cooling::{Cooling, Fleet},
    emergency::{CALM, Guard, URGENT},
    lock,
    monitor::{Client, Clients},
    ms,
    supervisor::{Patience, Reason, Run, Supervisor},
    telemetry::Hub,
    time::Clock,
};
use nocue_core::{
    color::Rgb,
    config::*,
    cooling::*,
    device::*,
    lighting::LightingEngine,
    limit::{Limit, Stop},
    option::Options,
    scene::Moment,
    sensor::{SensorSnapshot, ids},
    state::{AlertLevel, CoolingStatus, DeviceKind, SystemState},
    store::*,
};

/// For whoever only hands back all of them.
macro_rules! nothing_else {
    () => {
        fn hand_back_one(&self, _: &str, _: &Limit) -> Handback {
            unreachable!()
        }
        fn is_concerned(&self) -> bool {
            true
        }
        fn permit(&self, _: Option<&BTreeMap<String, bool>>) {}
        fn distrust(&self) {}
    };
}

mod api;
mod consent;
mod cooling;
mod lifecycle;
#[cfg(target_os = "linux")]
mod linux;
mod parts;
mod scenes;
mod stack;
mod stories;
mod workers;

fn until(mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < ms(4500), "Timed out waiting for fake hardware.");
        thread::sleep(ms(2));
    }
}

/// Does something that waits for the keeper.
fn kept<T: Send>(host: &Supervisor, work: impl FnOnce() -> T + Send) -> T {
    thread::scope(|scope| {
        let work = scope.spawn(work);
        while !work.is_finished() {
            host.poll();
            thread::sleep(ms(5));
        }
        work.join().unwrap()
    })
}

#[derive(Default)]
struct Trace(Mutex<Vec<String>>);
impl Trace {
    fn push(&self, s: &str) {
        lock(&self.0).push(s.into());
    }
    fn all(&self) -> Vec<String> {
        lock(&self.0).clone()
    }
    fn count(&self, s: &str) -> usize {
        lock(&self.0).iter().filter(|v| *v == s).count()
    }
    fn has(&self, s: &str) -> bool {
        self.count(s) > 0
    }
    fn tail(&self, items: &[&str]) {
        let all = self.all();
        assert!(all.ends_with(&items.iter().map(|v| v.to_string()).collect::<Vec<_>>()), "{all:?} should end with {items:?}");
    }
}
impl Log for Trace {
    fn event(&self, s: &str) {
        self.push(s);
    }
    fn problem(&self, s: &str) {
        self.push(s);
    }
    fn keep_out(&self, _: &str) {}
    fn recent(&self) -> String {
        self.all().join("\n")
    }
    fn finish(&self, _: Duration) {
        self.push("finish");
    }
}

type Callback = Arc<dyn Fn(&str, &Limit) -> DeviceResult<()> + Send + Sync>;
struct Board {
    id: DeviceIdentity,
    channels: Vec<CoolingChannel>,
    zones: Vec<LedZone>,
    has_coolant: AtomicBool,
    unidentified: AtomicBool,
    trace: Arc<Trace>,
    intercept: Mutex<Option<Callback>>,
    software: AtomicBool,
    ignore_release: AtomicBool,
    reading: Mutex<CoolingReading>,
    unknown: AtomicBool,
    wrong: AtomicU8,
    writes: Mutex<Vec<Duties>>,
    frames: Mutex<Vec<Vec<Rgb>>>,
    /// It follows rules by itself, and these are the ones it was given.
    is_self_driving: AtomicBool,
    rules: Mutex<Vec<BTreeMap<u8, OwnRule>>>,
}
impl Board {
    fn new(trace: Arc<Trace>) -> Arc<Self> {
        Arc::new(Self {
            id: DeviceIdentity { id: "board-secret".into(), name: "Fake".into(), firmware: None, is_tested: true },
            channels: vec![
                CoolingChannel { index: 0, key: "0".into(), kind: ChannelKind::Pump, name: "Pump".into(), tells_duty: true },
                CoolingChannel { index: 1, key: "1".into(), kind: ChannelKind::Fan, name: "Fan".into(), tells_duty: true },
            ],
            zones: vec![LedZone { id: "ring".into(), name: "Ring".into(), shape: LedShape::Ring, offset: 0, count: 2, places: vec![] }],
            has_coolant: true.into(),
            unidentified: false.into(),
            trace,
            intercept: Mutex::default(),
            software: false.into(),
            ignore_release: false.into(),
            unknown: false.into(),
            wrong: 0.into(),
            reading: Mutex::new(CoolingReading {
                coolant: Some(30.),
                probe: Some(29.),
                channels: vec![
                    ChannelReading { index: 0, rpm: Some(2000), duty: None },
                    ChannelReading { index: 1, rpm: Some(500), duty: None },
                ],
                others: vec![],
                broken: None,
            }),
            writes: Mutex::default(),
            frames: Mutex::default(),
            is_self_driving: false.into(),
            rules: Mutex::default(),
        })
    }
    fn on(&self, f: impl Fn(&str, &Limit) -> DeviceResult<()> + Send + Sync + 'static) {
        *lock(&self.intercept) = Some(Arc::new(f));
    }
    fn clear(&self) {
        *lock(&self.intercept) = None;
    }
    fn call(&self, op: &str, limit: &Limit) -> DeviceResult<()> {
        self.trace.push(op);
        let f = lock(&self.intercept).clone();
        if let Some(f) = f {
            f(op, limit)?;
        }
        Ok(())
    }
    fn last(&self) -> Duties {
        lock(&self.writes).last().cloned().unwrap_or_default()
    }
    fn temp(&self, t: Option<f64>) {
        lock(&self.reading).coolant = t;
    }
    fn pump(&self, rpm: Option<u16>) {
        if let Some(c) = lock(&self.reading).channels.first_mut() {
            c.rpm = rpm;
        }
    }
}
impl Device for Board {
    fn identity(&self) -> &DeviceIdentity {
        &self.id
    }
    fn close(&self) {
        let _ = self.call("dispose", &Limit::time_only(SECOND));
    }
}
impl CoolingDevice for Board {
    fn channels(&self) -> &[CoolingChannel] {
        &self.channels
    }
    fn is_unidentified_port(&self, index: u8) -> bool {
        index == 0 && self.unidentified.load(SeqCst)
    }
    fn has_coolant(&self) -> bool {
        self.has_coolant.load(SeqCst)
    }
    fn mode(&self, l: &Limit) -> DeviceResult<DeviceMode> {
        let sw = self.software.load(SeqCst);
        self.call(if sw { "mode" } else { "confirm" }, l)?;
        Ok(if sw { DeviceMode::Software } else { DeviceMode::Onboard })
    }
    fn set_mode(&self, m: DeviceMode, l: &Limit) -> DeviceResult<()> {
        let sw = m == DeviceMode::Software;
        if sw || !self.ignore_release.load(SeqCst) {
            self.software.store(sw, SeqCst);
        }
        self.call(if sw { "software" } else { "onboard" }, l)
    }
    fn read(&self, l: &Limit) -> DeviceResult<CoolingReading> {
        self.call("read", l)?;
        let mut r = lock(&self.reading).clone();
        let last = self.last();
        for c in &mut r.channels {
            c.duty = if c.index == 1 && self.unknown.load(SeqCst) {
                None
            } else if c.index == 1 && self.wrong.load(SeqCst) > 0 {
                Some(self.wrong.load(SeqCst))
            } else {
                last.get(&c.index).copied()
            };
        }
        Ok(r)
    }
    fn set_duties(&self, d: &Duties, l: &Limit) -> DeviceResult<Duties> {
        self.call(if d.values().all(|v| *v == 100) { "full" } else { "target" }, l)?;
        lock(&self.writes).push(d.clone());
        Ok(d.clone())
    }
    fn self_driving(&self) -> Option<&dyn SelfDriving> {
        self.is_self_driving.load(SeqCst).then_some(self as &dyn SelfDriving)
    }
    fn lights(self: Arc<Self>) -> Option<Arc<dyn LightingDevice>> {
        Some(self)
    }
}
impl SelfDriving for Board {
    fn abilities(&self) -> Abilities {
        Abilities { most_points: 7, ..Default::default() }
    }
    fn set_rules(&self, rules: &BTreeMap<u8, OwnRule>, l: &Limit) -> DeviceResult<()> {
        self.call("rules", l)?;
        lock(&self.rules).push(rules.clone());
        // From now on it runs as fast as it likes.
        lock(&self.writes).push([(0, 77), (1, 33)].into());
        Ok(())
    }
}
impl LightingDevice for Board {
    fn zones(&self) -> &[LedZone] {
        &self.zones
    }
    fn led_count(&self) -> usize {
        2
    }
    fn max_fps(&self) -> u32 {
        30
    }
    fn show(&self, f: &[Rgb], l: &Limit) -> DeviceResult<()> {
        self.call("show", l)?;
        lock(&self.frames).push(f.to_vec());
        Ok(())
    }
}
fn found(id: &str) -> Found {
    Found { id: id.into(), name: "Fake".into(), parent: None, is_tested: true }
}

struct LampPlug(Arc<Board>);
impl Family<dyn LightingDevice> for LampPlug {
    fn name(&self) -> &str {
        "Lights"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(vec![found("lamp")])
    }
    fn open(&self, _: &str, _: &Options, l: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        self.0.call("lighting-connect", l)?;
        Ok(Some(self.0.clone()))
    }
}

/// What can be connected at the moment, and the first one that was.
struct Plug(Mutex<Option<Arc<Board>>>, Arc<Board>);
impl Family<dyn CoolingDevice> for Plug {
    fn name(&self) -> &str {
        "Fake"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(lock(&self.0).iter().map(|board| found(&board.id.id)).collect())
    }
    fn open(&self, _: &str, _: &Options, l: &Limit) -> DeviceResult<Option<Arc<dyn CoolingDevice>>> {
        self.1.call("connect", l)?;
        Ok(lock(&self.0).clone().map(|b| b as Arc<dyn CoolingDevice>))
    }
}

/// Finds the cooler and hands it back.
struct Both(Arc<Plug>, Arc<Rescue>);
impl Family<dyn CoolingDevice> for Both {
    fn name(&self) -> &str {
        Family::name(&*self.0)
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.0.find()
    }
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn CoolingDevice>>> {
        self.0.open(id, options, limit)
    }
}
impl CoolerRescue for Both {
    fn hand_back(&self, which: Which, limit: &Limit) -> Handback {
        self.1.hand_back(which, limit)
    }
    fn hand_back_one(&self, id: &str, limit: &Limit) -> Handback {
        self.1.hand_back_one(id, limit)
    }
    fn is_concerned(&self) -> bool {
        self.1.is_concerned()
    }
    fn permit(&self, control: Option<&BTreeMap<String, bool>>) {
        self.1.permit(control);
    }
    fn distrust(&self) {
        self.1.distrust();
    }
}

struct Rescue {
    board: Arc<Board>,
    fails: AtomicBool,
    hangs: Mutex<Option<Stop>>,
    panics: AtomicBool,
    /// Another program talks to the cooler.
    heard: AtomicBool,
    /// Somebody talks to it, and it could be noCUE itself.
    unsure: AtomicBool,
    /// How long each look takes.
    slow: Mutex<Duration>,
    /// How long each look was allowed to take, and how long it was to listen if it was to listen.
    limits: Mutex<Vec<Duration>>,
    patience: Mutex<Vec<Duration>>,
    distrusted: AtomicUsize,
    /// How much had happened by the last time.
    doubted: AtomicUsize,
    permitted: Mutex<Option<BTreeMap<String, bool>>>,
}
impl CoolerRescue for Rescue {
    fn hand_back(&self, which: Which, limit: &Limit) -> Handback {
        lock(&self.limits).push(limit.remaining());
        if let Which::Silent { patience, .. } = which {
            lock(&self.patience).push(patience);
        }
        self.board.trace.push(match which {
            Which::All | Which::Unheard { .. } => "rescue",
            Which::Others => "others",
            Which::Silent { .. } => "listen",
        });
        assert!(!self.panics.load(SeqCst), "rescue panic");
        let hang = lock(&self.hangs).clone();
        if let Some(gate) = hang {
            gate.wait(ms(6000));
        }
        thread::sleep(*lock(&self.slow));
        // As the real driver, it sends nothing once the time is over.
        if self.fails.load(SeqCst) || limit.check().is_err() {
            return Handback::Failed;
        }
        match which {
            Which::Silent { .. } if self.unsure.load(SeqCst) => Handback::Listening,
            Which::Silent { .. } | Which::Unheard { .. } if self.heard.load(SeqCst) => Handback::Controlled,
            Which::Others => Handback::Done { rescued: false },
            _ => Handback::Done { rescued: self.board.software.swap(false, SeqCst) },
        }
    }
    fn hand_back_one(&self, _: &str, limit: &Limit) -> Handback {
        self.hand_back(Which::All, limit)
    }
    fn is_concerned(&self) -> bool {
        self.board.software.load(SeqCst)
    }
    fn permit(&self, control: Option<&BTreeMap<String, bool>>) {
        *lock(&self.permitted) = control.cloned();
    }
    fn distrust(&self) {
        self.distrusted.fetch_add(1, SeqCst);
        self.doubted.store(self.board.trace.all().len(), SeqCst);
    }
}

struct Engine {
    result: Mutex<CoolingDecision>,
    rules: Mutex<OwnRules>,
    seen: Mutex<Vec<SensorSnapshot>>,
    history: AtomicBool,
    panics: AtomicBool,
    resets: AtomicUsize,
}
struct Controller(Arc<Engine>);
impl CoolingController for Controller {
    fn reset(&mut self) {
        self.0.resets.fetch_add(1, SeqCst);
    }
    fn decide(&mut self, _: &CoolingConfig, _: Controlled<'_>, s: &SensorSnapshot) -> CoolingDecision {
        assert!(!self.0.panics.load(SeqCst), "injected controller panic");
        let mut seen = lock(&self.0.seen);
        seen.push(s.clone());
        let mut decision = lock(&self.0.result).clone();
        if self.0.history.load(SeqCst) {
            let hot = seen.iter().any(|s| s.get(ids::COOLANT) >= Some(55.));
            decision.duties.insert(1, if hot { 99 } else { 0 });
        }
        decision
    }
    fn rules(&mut self, _: &CoolingConfig, _: Controlled<'_>, _: &SensorSnapshot, abilities: &Abilities) -> OwnRules {
        assert_eq!(abilities.most_points, 7);
        lock(&self.0.rules).clone()
    }
}
impl ProfileCatalog for Engine {
    fn built_in(&self) -> &[CoolingProfile] {
        &[]
    }
    fn resolve(&self, c: &CoolingConfig) -> CoolingProfile {
        CoolingProfile { id: c.active_profile_id.clone(), ..Default::default() }
    }
    fn evaluate(&self, _: &[CurvePoint], _: f64) -> u8 {
        60
    }
}
impl LightingEngine for Engine {
    fn render(&self, _: &LightingConfig, _: &str, _: &[LedZone], _: &SensorSnapshot, _: Duration, f: &mut [Rgb]) {
        f.fill(Rgb::BLACK);
    }
    fn is_still(&self, _: &LightingConfig, _: &str, _: &[LedZone]) -> bool {
        true
    }
}

/// Whether iCUE runs, and what has been asked about it. The ones that can be ended share it.
#[derive(Default)]
struct FakeClients {
    running: Arc<AtomicBool>,
    service_error: AtomicBool,
    /// Nobody can say whether any is running.
    unknown: AtomicBool,
    /// One of them may not be ended.
    untrusted: AtomicBool,
    trace: Arc<Trace>,
    stop_gate: Mutex<Option<Stop>>,
    /// Nobody gets the list of processes before that.
    hangs: Mutex<Option<Stop>>,
    /// It takes that long to find out which ones may be ended, and that long until they are gone.
    slow_close: Mutex<(Duration, Duration)>,
}
struct FakeClient(Arc<AtomicBool>, Arc<Trace>, Duration);
impl Client for FakeClient {
    fn end(&self) -> bool {
        self.1.push("close");
        self.0.store(false, SeqCst);
        true
    }
    fn is_gone(&self, _: Duration) -> bool {
        thread::sleep(self.2);
        true
    }
}
impl Clients for FakeClients {
    fn forget(&self) {
        self.trace.push("forget");
    }
    fn running(&self) -> Result<bool, String> {
        self.trace.push("look");
        // What was true when it began.
        let answer = self.running.load(SeqCst);
        let hangs = lock(&self.hangs).clone();
        if let Some(gate) = hangs {
            gate.wait(ms(6000));
        }
        if self.unknown.load(SeqCst) { Err("no answer".into()) } else { Ok(answer) }
    }
    fn stop_services(&self) -> bool {
        self.trace.push("services");
        if let Some(stop) = lock(&self.stop_gate).clone() {
            stop.wait(ms(6000));
        }
        !self.service_error.load(SeqCst)
    }
    fn find_clients(&self) -> (Vec<Box<dyn Client>>, bool) {
        self.trace.push("find");
        let (find, gone) = *lock(&self.slow_close);
        thread::sleep(find);
        if self.untrusted.load(SeqCst) {
            return (vec![], false);
        }
        (vec![Box::new(FakeClient(self.running.clone(), self.trace.clone(), gone))], true)
    }
}

struct Rig {
    clock: Clock,
    hub: Arc<Hub>,
    host: Arc<Supervisor>,
    trace: Arc<Trace>,
    log: Arc<Trace>,
    board: Arc<Board>,
    plug: Arc<Plug>,
    rescue: Arc<Rescue>,
    both: Arc<Both>,
    engine: Arc<Engine>,
    clients: Arc<FakeClients>,
    cooling: Option<Cooling>,
}
impl Rig {
    fn new() -> Self {
        Self::with(Patience::default())
    }
    /// An alarm goes on for ten times the short one.
    fn with(patience: Patience) -> Self {
        let clock = Clock::manual();
        let log = Arc::<Trace>::default();
        let mut hub = Hub::new(clock.clone(), log.clone(), Consent::default());
        let noon = clock.clone();
        hub.moment = Box::new(move || {
            let gone = noon.now();
            let elapsed = 12 * 3600 + gone.as_secs();
            Moment {
                now: 1_800_000_000_000 + gone.as_millis() as u64,
                second: (elapsed % 86_400) as u32,
                weekday: ((1 + elapsed / 86_400) % 7) as u8,
            }
        });
        hub.session = || 7;
        let hub = Arc::new(hub);
        {
            let mut settings = lock(&hub.settings);
            settings.usable = true;
            Arc::make_mut(&mut settings.config).cooling.critical_coolant = 55.;
        }
        let trace = Arc::<Trace>::default();
        let board = Board::new(trace.clone());
        let plug = Arc::new(Plug(Mutex::new(Some(board.clone())), board.clone()));
        let rescue = Arc::new(Rescue {
            board: board.clone(),
            fails: false.into(),
            panics: false.into(),
            hangs: Mutex::default(),
            heard: false.into(),
            slow: Mutex::default(),
            unsure: false.into(),
            limits: Mutex::default(),
            patience: Mutex::default(),
            distrusted: 0.into(),
            doubted: 0.into(),
            permitted: Mutex::default(),
        });
        let engine = Arc::new(Engine {
            history: false.into(),
            panics: false.into(),
            resets: 0.into(),
            seen: Mutex::default(),
            rules: Mutex::new(OwnRules { rules: [(0, OwnRule::Fixed(70)), (1, OwnRule::Curve(vec![]))].into(), reason: String::new() }),
            result: Mutex::new(CoolingDecision {
                duties: Duties::from([(0, 60), (1, 35)]),
                follows: [(1, ids::COOLANT.into())].into(),
                status: CoolingStatus::Normal,
                reason: String::new(),
            }),
        });
        let exit = trace.clone();
        let guard = Guard::new(Arc::new(move || exit.push("exit")));
        let clients = Arc::<FakeClients>::default();
        let host = Supervisor::new(hub.clone(), guard, clients.clone(), patience);
        assert!(host.care.start(rescue.clone()).is_ok());
        let both = Arc::new(Both(plug.clone(), rescue.clone()));
        let controller = Box::new(Controller(engine.clone()));
        let cooling =
            Some(Cooling::new(0, found("board-secret"), hub.clone(), host.guard.clone(), both.clone(), controller, engine.clone()));
        Self { clock, hub, host, trace, log, board, plug, rescue, both, engine, clients, cooling }
    }
    /// Whoever makes a loop for every cooler that turns up in these families.
    fn fleet(&self, coolers: Vec<Arc<dyn crate::Cooler>>) -> Fleet {
        let engine = self.engine.clone();
        Fleet {
            hub: self.hub.clone(),
            guard: self.host.guard.clone(),
            coolers,
            controller: Arc::new(move || Box::new(Controller(engine.clone()))),
            profiles: self.engine.clone(),
            known: Default::default(),
        }
    }
    /// The watchdog itself sleeps through the test. `looks` does its work.
    fn guard(&self) {
        assert!(self.host.start_guard(self.rescue.clone(), SECOND * 3600).is_ok());
    }
    fn looks(&self, n: u32) {
        for _ in 0..n {
            self.host.guard.look();
        }
    }
    fn owes(&self) -> bool {
        self.host.guard.debt.is_open()
    }
    fn is_left(&self) -> bool {
        self.board.software.load(SeqCst)
    }
    /// The loop has let go of its cooler. The next look at the others, which are all there are now, confirms that nobody depends on noCUE.
    fn settles(&self) {
        assert!(self.owes() && !self.host.guard.controls_any());
        self.host.care.look(Ask::Others, || false);
        assert!(!self.owes());
    }
    /// Starts the loop. There is no keeper: the test polls when it wants to.
    fn start(&mut self) {
        self.guard();
        self.ready();
        self.host.poll();
    }
    /// The loop waits for a run.
    fn ready(&mut self) {
        let Some(c) = self.cooling.take() else { panic!("Already started") };
        assert!(self.host.start(self.fleet(vec![])).is_ok());
        self.host.control(c);
    }
    fn light(&self) -> Option<Arc<crate::telemetry::SharedLight>> {
        lock(&self.hub.lights).get("board-secret").cloned()
    }
    fn tick(&mut self) {
        if let Some(c) = &mut self.cooling {
            c.tick(&Stop::new());
        } else {
            panic!("Already threaded");
        }
        self.clock.advance(1000);
    }
    fn passes(&mut self, n: usize) {
        for _ in 0..n {
            self.tick();
        }
    }
    fn state(&self) -> Arc<SystemState> {
        self.hub.capture()
    }
    fn has_alert(&self, code: &str) -> bool {
        self.state().alerts.iter().any(|a| a.code == code)
    }
    fn rescues(&self) -> usize {
        self.trace.count("rescue")
    }
    fn full(&self) {
        assert_eq!(self.board.last(), Duties::from([(0, 100), (1, 100)]));
    }
    fn disconnect(&self) {
        *lock(&self.plug.0) = None;
    }
    fn reconnect(&self) -> Arc<Board> {
        let device = Board::new(self.trace.clone());
        *lock(&self.plug.0) = Some(device.clone());
        device
    }
}
impl Drop for Rig {
    fn drop(&mut self) {
        if self.cooling.is_none() && !self.host.guard.is_ending() {
            self.host.halt(Reason::Shutdown);
        }
        self.host.done.request();
        self.host.finish();
    }
}
