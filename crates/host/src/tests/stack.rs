// SPDX-License-Identifier: GPL-3.0-or-later
//! The real supervisor, guard, cooling loop, driver and controller together. Only the HID layer, iCUE and the end of the process are fake.
//! Many of these stories were found by reviewers who tried to leave a cooler frozen.
use super::*;
use nocue_cooler::fake;

mod edges;

struct Stack {
    clock: Clock,
    hub: Arc<Hub>,
    host: Arc<Supervisor>,
    trace: Arc<Trace>,
    clients: Arc<FakeClients>,
    /// Until it is started. Before that the test itself makes a loop for every cooler, and runs them.
    fleet: Option<Fleet>,
    cooling: Vec<Cooling>,
    wire: Arc<fake::Rig>,
}

pub(super) fn fleet(hub: &Arc<Hub>, guard: &Arc<Guard>, coolers: Vec<Arc<dyn crate::Cooler>>) -> Fleet {
    Fleet {
        hub: hub.clone(),
        guard: guard.clone(),
        coolers,
        controller: Arc::new(|| Box::new(nocue_engine::Controller::new())),
        profiles: Arc::new(nocue_engine::Catalog),
        known: Default::default(),
    }
}

/// Fast enough for a test, and slow enough for one that runs on a busy PC.
const QUICK: Patience = Patience { short: ms(300), doubtful: ms(400), usual: ms(600) };

impl Stack {
    fn new() -> Self {
        let wire = fake::Rig::new();
        wire.controller.temp(300);
        Self::on(Arc::new(wire))
    }
    /// Another process with the same coolers.
    fn on(wire: Arc<fake::Rig>) -> Self {
        let hid = wire.hid.clone();
        Self::with(wire, hid)
    }
    fn with(wire: Arc<fake::Rig>, hid: Arc<dyn nocue_core::hid::HidSystem>) -> Self {
        let clock = Clock::manual();
        let trace = Arc::<Trace>::default();
        let hub = Arc::new(Hub::new(clock.clone(), Arc::<Trace>::default(), Consent::default()));
        lock(&hub.settings).usable = true;
        let exit = trace.clone();
        let guard = Guard::new(Arc::new(move || exit.push("exit")));
        let clients = Arc::<FakeClients>::default();
        let host = Supervisor::new(hub.clone(), guard.clone(), clients.clone(), QUICK);
        let connector = Arc::new(wire.connector_for(hid));
        assert!(host.start_guard(connector.clone(), SECOND * 3600).is_ok());
        assert!(host.care.start(connector.clone()).is_ok());
        let fleet = fleet(&hub, &guard, vec![connector]);
        Self { clock, hub, host, trace, clients, fleet: Some(fleet), cooling: vec![], wire }
    }
    fn start(&mut self) {
        let Some(fleet) = self.fleet.take() else { panic!("Already started") };
        assert!(self.host.start(fleet).is_ok());
        self.host.poll();
    }
    /// Until every cooler is under control.
    fn runs(&mut self) {
        self.start();
        until(|| self.controlled() == lock(&self.wire.hid.controllers).len());
    }
    /// How many coolers follow their profile.
    fn controlled(&self) -> usize {
        self.hub.capture().devices.iter().filter(|d| d.cooling == Some(CoolingStatus::Normal)).count()
    }
    fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.cooling.extend(self.fleet.as_mut().map(Fleet::newcomers).unwrap_or_default());
            for cooling in &mut self.cooling {
                cooling.tick(&Stop::new());
            }
            self.clock.advance(1000);
        }
    }
    /// Nobody makes a loop for this one, for example because Windows has no thread left.
    fn leaves_out(&mut self, cooler: &fake::Controller) {
        let serial = cooler.info.serial.as_deref().unwrap_or_default();
        self.fleet.as_mut().unwrap().known.insert(format!("commander-core:{serial}"));
    }
    /// What the keeper does every few seconds while noCUE controls something.
    fn asks_the_others(&self) -> Handback {
        self.host.care.look(Ask::Others, || false)
    }
    /// The end of a run, and nobody else looks at the coolers.
    fn naps(&mut self) {
        for cooling in &mut self.cooling {
            cooling.release();
            cooling.parked();
        }
    }
    fn has_alert(&self, code: &str) -> bool {
        self.hub.capture().alerts.iter().any(|a| a.code == code)
    }
    fn profile(&self, pump: u8, fans: u8) {
        let mut settings = lock(&self.hub.settings);
        let cooling = &mut Arc::make_mut(&mut settings.config).cooling;
        cooling.active_profile_id = "test".into();
        let rule = |fixed_percent| ChannelRule { fixed_percent, ..Default::default() };
        cooling.profiles =
            vec![CoolingProfile { id: "test".into(), name: "Test".into(), pump: rule(pump), fans: rule(fans), ..Default::default() }];
    }
    /// What the owner of the first cooler says.
    fn answer(&self, may: bool) {
        let device = DeviceConfig { control: Some(may), ..Default::default() };
        let mut settings = lock(&self.hub.settings);
        Arc::make_mut(&mut settings.config).devices.insert("commander-core:ABC123".into(), device);
        self.hub.consent.learn(&settings.config, &*self.hub.log);
    }
    fn first(&self) -> Arc<fake::Controller> {
        self.wire.controller.clone()
    }
    fn second(&self) -> Arc<fake::Controller> {
        let second = fake::Controller::new(0x0c32, "SECOND");
        second.temp(300);
        lock(&self.wire.hid.controllers).push(second.clone());
        second
    }
    fn unplug(&self, cooler: &fake::Controller) {
        lock(&self.wire.hid.controllers).retain(|c| c.info != cooler.info);
        for handle in self.wire.hid.opened().iter().filter(|h| h.belongs_to(cooler)) {
            handle.unplugged.store(true, SeqCst);
        }
    }
    /// Everything that noCUE has sent to anybody.
    fn sent(&self) -> usize {
        self.wire.hid.opened().iter().filter(|h| !h.is_foreign()).map(|h| h.sent().len()).sum()
    }
    /// What another process would find out.
    fn is_left(&self) -> bool {
        self.first().mode() == 2
    }
    fn plug_in(&self, cooler: &Arc<fake::Controller>) {
        lock(&self.wire.hid.controllers).push(cooler.clone());
    }
    /// iCUE runs and controls everything that is there, until the test ends it.
    fn icue(&self) -> Icue {
        let all = lock(&self.wire.hid.controllers).clone();
        self.icue_on(&all)
    }
    fn icue_on(&self, coolers: &[Arc<fake::Controller>]) -> Icue {
        self.clients.running.store(true, SeqCst);
        Icue::begin(&self.wire, coolers, self.clients.clone())
    }
}
impl Drop for Stack {
    fn drop(&mut self) {
        self.host.done.request();
        self.host.finish();
    }
}

/// Talks to the coolers as iCUE does, and leaves them as they are when it ends.
struct Icue(Stop, Option<thread::JoinHandle<()>>, Arc<FakeClients>);
impl Icue {
    fn begin(wire: &fake::Rig, coolers: &[Arc<fake::Controller>], clients: Arc<FakeClients>) -> Self {
        let stop = Stop::new();
        let handles: Vec<_> = coolers.iter().map(|c| wire.other_program(c)).collect();
        coolers.iter().for_each(|c| left_behind(c, 20));
        let ended = stop.clone();
        let asks = move || {
            while !ended.wait(ms(50)) {
                handles.iter().for_each(|h| h.ask())
            }
        };
        Self(stop, Some(thread::spawn(asks)), clients)
    }
    /// It is still there, but does nothing any more.
    fn hangs(&mut self) {
        self.0.request();
        if let Some(thread) = self.1.take() {
            assert!(thread.join().is_ok());
        }
    }
    fn ends(mut self) {
        self.hangs();
        self.2.running.store(false, SeqCst);
    }
}
impl Drop for Icue {
    fn drop(&mut self) {
        self.0.request();
    }
}

/// Fans and pump.
pub(super) fn duties(c: &fake::Controller) -> (u8, u8) {
    let of = |channel: usize| c.payload("duty.read").get(8 + 4 * channel).copied().unwrap_or_default();
    (of(1), of(0))
}

/// Software mode, pump 60%, fans at `fans`: how a dead iCUE or noCUE leaves a cooler.
fn left_behind(c: &fake::Controller, fans: u8) {
    c.mode.store(2, SeqCst);
    c.edit("duty.read", |p| {
        for i in 0..7 {
            if let Some(v) = p.get_mut(8 + 4 * i) {
                *v = if i == 0 { 60 } else { fans };
            }
        }
    });
}

/// Polls until everybody has listened for long enough.
fn listens(s: &Stack) {
    let start = Instant::now();
    while start.elapsed() < ms(900) {
        s.host.poll();
        thread::sleep(ms(20));
    }
}

#[test]
fn every_cooler_is_taken_over_from_whoever_left_it_frozen() {
    let mut s = Stack::new();
    let second = s.second();
    let icue = s.icue();
    s.host.poll();
    second.temp(700);
    icue.ends();
    s.start();
    // The case fans on either controller may be cooling the hot radiator.
    until(|| {
        s.hub.capture().devices.iter().filter(|d| d.cooling == Some(CoolingStatus::Critical)).count() == 2
            && duties(&second) == (100, 100)
            && duties(&s.first()) == (100, 100)
            && s.first().mode() == 2
    });
    assert_eq!(second.mode(), 2);
    assert!(s.host.halt(Reason::Stop));
    assert_eq!((s.first().mode(), second.mode()), (1, 1));
}

/// The controller acknowledges every duty write and changes nothing, or another program undoes it at once.
#[test]
fn a_cooler_that_does_not_follow_when_it_matters_gets_its_own_mode() {
    let mut s = Stack::new();
    s.ticks(3);
    assert_eq!(duties(&s.first()).0, 30);
    s.wire.hid.first().intercept(|h, q, _| {
        if q[2] == 6 && q[3] == 1 {
            h.undo_duties(30);
        }
    });
    // While all is well it only says so.
    s.ticks(20);
    assert_eq!(s.first().mode(), 2);
    s.first().temp(600);
    s.ticks(5);
    assert_eq!(s.first().mode(), 2);
    s.ticks(2);
    assert_eq!(s.first().mode(), 1);
    assert!(s.has_alert("cooler-ignored") && s.has_alert("coolant-critical"));
    // It is left alone for a minute, and then gets another chance.
    s.ticks(55);
    assert_eq!(s.first().mode(), 1);
    s.first().temp(300);
    s.ticks(8);
    assert_eq!(s.first().mode(), 2);
    assert!(!s.has_alert("cooler-ignored") && !s.has_alert("coolant-critical"));
    assert!(!s.trace.has("exit"));
}

/// Its predecessor died, and the cooler is just resetting its USB connection when this process looks for the first time.
#[test]
fn a_cooler_that_was_not_there_at_first_is_not_forgotten() {
    let mut s = Stack::new();
    left_behind(&s.first(), 17);
    let first = s.first();
    s.unplug(&first);
    s.start();
    until(|| s.wire.hid.enumerations.load(SeqCst) > 2);
    s.plug_in(&first);
    assert!(s.host.halt(Reason::Stop));
    assert_eq!(first.mode(), 1);
}

#[test]
fn a_cooler_that_nobody_controls_and_that_ignores_the_first_command_gets_another_one() {
    let mut s = Stack::new();
    let second = s.second();
    s.leaves_out(&second);
    left_behind(&second, 12);
    second.ignore_mode.store(true, SeqCst);
    s.start();
    until(|| s.controlled() == 1);
    s.host.poll();
    assert!(s.has_alert("other-cooler"));
    assert_eq!(second.mode(), 2);
    second.ignore_mode.store(false, SeqCst);
    s.clock.advance(1000);
    s.host.poll();
    assert!(!s.has_alert("other-cooler"));
    assert_eq!((s.first().mode(), second.mode()), (2, 1));
    // It arrives late, or changes its mode. Within ten seconds somebody looks.
    left_behind(&second, 12);
    s.clock.advance(10_000);
    s.host.poll();
    assert_eq!(second.mode(), 1);
    // And on the way out everybody is asked.
    left_behind(&second, 12);
    assert!(s.host.halt(Reason::Stop));
    assert_eq!((s.first().mode(), second.mode()), (1, 1));
}

/// Ours drops out at 0% and 50%. Its neighbour confirms onboard mode, which says nothing about ours.
#[test]
fn a_cooler_that_drops_out_is_missed_until_it_confirms_itself() {
    let mut s = Stack::new();
    s.profile(50, 0);
    s.ticks(1);
    let first = s.first();
    assert_eq!(duties(&first), (0, 50));
    let second = s.second();
    s.leaves_out(&second);
    s.unplug(&first);
    s.ticks(5);
    assert_eq!((first.mode(), second.mode()), (2, 1));
    assert!(s.has_alert("release-failed"));
    assert!(!s.host.halt(Reason::Suspend));
    s.host.resume();
    s.plug_in(&first);
    s.ticks(1);
    // Under control again, and it was always this one.
    assert_eq!((first.mode(), second.mode()), (2, 1));
    assert_eq!(s.hub.capture().cooling, CoolingStatus::Normal);
    s.asks_the_others();
    assert!(!s.has_alert("release-failed"));
    s.naps();
    assert!(s.host.halt(Reason::Stop));
    assert_eq!((first.mode(), second.mode()), (1, 1));
}

/// The last thing it said was 59 degrees.
#[test]
fn a_measurement_in_hand_counts_even_if_the_connection_breaks_before_the_next_one() {
    let mut s = Stack::new();
    s.profile(50, 0);
    s.ticks(1);
    s.first().temp(590);
    s.wire.hid.first().intercept(|h, q, r| {
        if q[2] == 8 && r[4] == 7 {
            h.unplugged.store(true, SeqCst);
        }
    });
    s.ticks(1);
    assert!(s.has_alert("coolant-critical"));
    assert_eq!(s.first().mode(), 1);
    // Below the limit of 52, but not below 47.
    s.first().temp(510);
    s.ticks(1);
    assert_eq!((s.first().mode(), duties(&s.first())), (2, (100, 100)));
    s.first().temp(469);
    s.ticks(1);
    assert!(!s.has_alert("coolant-critical"));
}

#[test]
fn a_nap_after_full_speed_does_not_drop_everything_to_the_profile() {
    let mut s = Stack::new();
    s.profile(50, 0);
    s.ticks(1);
    s.first().temp(590);
    s.ticks(1);
    assert_eq!(duties(&s.first()), (100, 100));
    s.naps();
    s.first().temp(460);
    s.ticks(1);
    assert_eq!(duties(&s.first()), (99, 99));
}

/// With the real controller, which comes down by one point a second itself. For a moment both ask for the same.
#[test]
fn neither_an_edit_nor_a_missing_reading_ends_the_landing() {
    let hot = || {
        let mut s = Stack::new();
        s.profile(65, 30);
        s.ticks(2);
        s.first().temp(590);
        s.ticks(1);
        assert_eq!(duties(&s.first()), (100, 100));
        s.first().temp(300);
        s.ticks(1);
        assert_eq!(duties(&s.first()), (99, 99));
        s
    };
    let mut s = hot();
    s.profile(50, 0);
    s.ticks(1);
    assert_eq!(duties(&s.first()), (98, 98));
    s.first().temp(0);
    s.ticks(1);
    s.first().temp(300);
    s.ticks(1);
    assert_eq!(duties(&s.first()), (96, 96));
    s.ticks(100);
    assert_eq!(duties(&s.first()), (0, 50));

    let mut s = hot();
    s.profile(100, 0);
    s.ticks(29);
    assert_eq!(duties(&s.first()), (70, 100));
    s.profile(50, 0);
    s.ticks(1);
    assert_eq!(duties(&s.first()), (69, 69));
}

#[test]
fn a_hot_cooler_is_still_hot_after_a_nap() {
    let mut s = Stack::new();
    s.profile(50, 0);
    s.first().temp(530);
    s.ticks(1);
    s.naps();
    s.first().temp(480);
    s.ticks(1);
    assert_eq!(duties(&s.first()), (100, 100));
    assert!(s.has_alert("coolant-critical"));
}

/// Hot, ignored, and left to itself for a minute. In that minute iCUE starts, takes the cooler, and dies, all between two looks.
#[test]
fn a_resting_cooler_is_not_left_to_whoever_comes_and_goes() {
    let mut s = Stack::new();
    s.ticks(2);
    s.wire.hid.first().intercept(|h, q, _| {
        if q[2..4] == [6, 1] {
            h.undo_duties(20);
        }
    });
    s.first().temp(600);
    s.ticks(7);
    assert!(s.has_alert("cooler-ignored"));
    assert_eq!(s.first().mode(), 1);
    left_behind(&s.first(), 12);
    s.ticks(1);
    assert_eq!(s.first().mode(), 1);
}

/// iCUE is there and does its work. noCUE sends nothing at all.
#[test]
fn a_cooler_that_icue_controls_is_never_touched() {
    let mut s = Stack::new();
    let second = s.second();
    s.runs();
    let icue = s.icue();
    s.host.poll();
    // Its own handoff may have come in between.
    for controller in [&s.first(), &second] {
        left_behind(controller, 20);
    }
    let before = s.sent();
    for _ in 0..3 {
        s.clock.advance(31_000);
        listens(&s);
    }
    assert_eq!(s.sent(), before);
    assert_eq!((s.first().mode(), second.mode()), (2, 2));
    assert!(s.host.halt(Reason::Stop));
    assert_eq!(s.sent(), before);
    icue.ends();
}

/// It still runs, but hangs, and the cooler stays as it was. This has happened.
#[test]
fn a_cooler_that_a_hanging_icue_has_left_alone_is_freed() {
    let s = Stack::new();
    let second = s.second();
    let mut icue = s.icue();
    listens(&s);
    assert_eq!((s.first().mode(), second.mode()), (2, 2));
    icue.hangs();
    s.clock.advance(31_000);
    listens(&s);
    assert_eq!((s.first().mode(), second.mode()), (1, 1));
    assert_eq!(s.hub.capture().cooling, CoolingStatus::Blocked);
}

/// The one before could not hand the cooler back and was ended. This one finds somebody called iCUE, who does nothing.
#[test]
fn a_new_process_finds_out_that_nobody_controls_the_cooler() {
    let first = Stack::new();
    left_behind(&first.first(), 35);
    let next = Stack::on(first.wire.clone());
    next.clients.running.store(true, SeqCst);
    listens(&next);
    assert_eq!(next.first().mode(), 1);
    assert!(next.host.halt(Reason::Stop));
}

/// Both handles fail at the moment iCUE starts, and the cooler answers again a little later.
#[test]
fn a_handoff_to_icue_that_failed_is_settled_by_whoever_looks_after_the_cooler_then() {
    for takes_over in [false, true] {
        let mut s = Stack::new();
        s.runs();
        s.first().ignore_mode.store(true, SeqCst);
        s.clients.running.store(true, SeqCst);
        s.host.poll();
        assert!(s.has_alert("release-failed"));
        assert_eq!(s.first().mode(), 2);
        s.first().ignore_mode.store(false, SeqCst);
        let icue = takes_over.then(|| s.icue());
        listens(&s);
        assert!(!s.has_alert("release-failed") && !s.host.guard.debt.is_open());
        assert_eq!(s.first().mode(), if takes_over { 2 } else { 1 });
        for _ in 0..CALM / 2 {
            s.host.guard.keeper.beat();
            s.host.guard.look();
        }
        assert!(!s.trace.has("exit"));
        drop(icue);
    }
}

/// One of the two is iCUE's again before the other one answers. The first must not lose it for that.
#[test]
fn only_the_cooler_that_did_not_answer_is_asked_again() {
    let mut s = Stack::new();
    let second = s.second();
    s.runs();
    second.ignore_mode.store(true, SeqCst);
    left_behind(&second, 10);
    s.clients.running.store(true, SeqCst);
    s.host.poll();
    assert_eq!((s.first().mode(), second.mode()), (1, 2));
    assert!(s.host.guard.debt.is_open());
    let icue = s.wire.other_program(&s.first());
    second.ignore_mode.store(false, SeqCst);
    let start = Instant::now();
    while s.host.guard.debt.is_open() {
        assert!(start.elapsed() < SECOND * 4);
        icue.ask();
        s.host.poll();
        thread::sleep(ms(20));
    }
    assert_eq!((s.first().mode(), second.mode()), (2, 1));
}

/// `rescue` runs a minute after the third crash. By then the user may have started the service again.
#[test]
fn a_late_rescue_leaves_a_service_that_runs_again_alone() {
    let mut s = Stack::new();
    s.ticks(1);
    let other: Arc<dyn CoolerRescue> = Arc::new(s.wire.connector_for(s.wire.hid.clone()));
    let effort = crate::command::Effort { time: SECOND * 3, none: Some(ms(300)), stuck: SECOND };
    let listen = |since| move || Which::Silent { patience: ms(400), since };
    let begin = Instant::now();
    let rescue = thread::spawn(move || crate::command::free(&other, listen(begin), effort));
    while !rescue.is_finished() {
        s.ticks(1);
        assert_eq!(s.first().mode(), 2);
        thread::sleep(ms(50));
    }
    assert!(rescue.join().unwrap());
    // Once nobody talks to it any more, it is freed.
    let other: Arc<dyn CoolerRescue> = Arc::new(s.wire.connector_for(s.wire.hid.clone()));
    assert!(crate::command::free(&other, listen(Instant::now()), effort));
    assert_eq!(s.first().mode(), 1);
}

/// With the real driver: what is stuck in Windows is stuck once, not once a second.
#[test]
fn a_driver_that_hangs_ties_up_one_thread_and_ends_the_process() {
    let s = Stack::new();
    left_behind(&s.first(), 18);
    let (gate, inside) = (Stop::new(), Arc::<AtomicUsize>::default());
    let (wait, count) = (gate.clone(), inside.clone());
    *lock(&s.wire.hid.on_enumerate) = Some(Arc::new(move || {
        count.fetch_add(1, SeqCst);
        wait.wait(ms(9000));
    }));
    for _ in 0..3 {
        s.host.poll();
    }
    assert_eq!(inside.load(SeqCst), 1);
    for _ in 0..URGENT {
        s.host.guard.keeper.beat();
        s.host.guard.look();
    }
    assert!(s.trace.has("exit"));
    // The watchdog has asked both of its own, and they got stuck as well. That is all.
    assert_eq!(inside.load(SeqCst), 3);
    gate.request();
}

#[test]
fn the_loop_of_every_cooler_has_its_own_place_under_the_watchdog() {
    let mut s = Stack::new();
    s.second();
    s.runs();
    let watched: Vec<_> = s.host.guard.loops.iter().map(|pulse| pulse.look() > 0).collect();
    assert_eq!((&watched[..2], watched[2..].iter().any(|is_watched| *is_watched)), (&[true, true][..], false));
    assert!(s.host.halt(Reason::Stop));
}

/// Not even a question, however long that takes.
#[test]
fn nothing_is_said_to_a_cooler_before_its_owner_has_agreed() {
    let wire = fake::Rig::pid(0x0c1c);
    wire.controller.temp(300);
    let mut s = Stack::on(Arc::new(wire));
    s.ticks(20);
    let state = s.hub.capture();
    assert!(s.sent() == 0 && s.first().mode() == 1);
    assert!(state.devices.iter().any(|cooler| cooler.needs_consent && cooler.connected) && state.channels.is_empty());
    s.answer(true);
    s.ticks(3);
    assert!(s.is_left() && s.hub.capture().cooling == CoolingStatus::Normal);
    // They have changed their mind. The cooler gets its own mode back at once, and hears nothing after that.
    s.answer(false);
    s.ticks(1);
    assert!(!s.is_left());
    let sent = s.sent();
    s.ticks(20);
    assert_eq!(s.sent(), sent);
    assert!(s.hub.capture().devices.iter().all(|cooler| !cooler.needs_consent));
}
