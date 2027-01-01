// SPDX-License-Identifier: GPL-3.0-or-later
//! Two things that happen at the worst possible moment. Each of these has left a cooler frozen once, at the hands of a reviewer.
use super::*;
use crate::command::{Effort, free};
use nocue_core::hid::{HidConnection, HidInfo, HidSystem};

/// The sleep budget includes 1.2 seconds listening for iCUE. Several controllers cannot then
/// spend the remaining time waiting for one another's confirmations.
#[test]
fn four_silent_cores_are_released_before_sleep() {
    let rig = fake::Rig::new();
    let mut controllers = vec![rig.controller.clone()];
    controllers.extend(["SECOND", "THIRD", "FOURTH"].map(|id| fake::Controller::new(0x0c32, id)));
    for c in &controllers {
        left_behind(c, 25);
    }
    *lock(&rig.hid.controllers) = controllers.clone();
    *lock(&rig.hid.filter) = Some(Arc::new(|_, _, _| thread::sleep(ms(50))));
    let clients = Arc::<FakeClients>::default();
    clients.running.store(true, SeqCst);
    let hub = Arc::new(Hub::new(Clock::manual(), Arc::new(NoLog), Consent::default()));
    let host = Supervisor::new(hub, Guard::new(Arc::new(|| {})), clients, Patience::default());
    let rescue = Arc::new(crate::everyone::Everyone::recovering(vec![Arc::new(rig.connector.clone())]));
    host.care.start(rescue).unwrap();
    let ok = host.halt(Reason::Suspend);
    host.finish();
    let modes: Vec<_> = controllers.iter().map(|c| c.mode()).collect();
    assert_eq!(modes, [1; 4]);
    assert!(ok);
}

/// Somebody who gets stuck once: says when he is inside, and stays there until he is let go.
#[derive(Clone)]
struct Gate {
    inside: Stop,
    open: Stop,
    used: Arc<AtomicBool>,
}
impl Gate {
    fn new() -> Self {
        Self { inside: Stop::new(), open: Stop::new(), used: Arc::default() }
    }
    fn pass(&self) {
        if !self.used.swap(true, SeqCst) {
            self.inside.request();
            self.open.wait(SECOND * 9);
        }
    }
    fn on_the_next_look(s: &Stack) -> Self {
        let gate = Self::new();
        let hold = gate.clone();
        *lock(&s.wire.hid.on_enumerate) = Some(Arc::new(move || hold.pass()));
        gate
    }
}

/// The coolers behind a driver that has faults of its own.
struct Faulty {
    hid: Arc<fake::FakeHid>,
    /// Closing a handle takes as long as this does.
    close: Gate,
    /// Everything gets through to the coolers, and nothing that they answer comes back.
    is_mute: Arc<AtomicBool>,
}
struct Handle(Box<dyn HidConnection>, Gate, Arc<AtomicBool>);

impl HidSystem for Faulty {
    fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
        self.hid.enumerate(vendor)
    }
    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        Ok(Box::new(Handle(self.hid.open(info)?, self.close.clone(), self.is_mute.clone())))
    }
}
impl HidConnection for Handle {
    fn info(&self) -> &HidInfo {
        self.0.info()
    }
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        while self.2.load(SeqCst) {
            self.0.discard_input()?;
            limit.check()?;
            thread::sleep(ms(1));
        }
        self.0.read(report, limit)
    }
    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.0.write(report, limit)
    }
    fn set_feature(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        unreachable!()
    }
    fn get_feature(&self, _: &mut [u8], _: &Limit) -> DeviceResult<()> {
        unreachable!()
    }
    fn discard_input(&self) -> DeviceResult<()> {
        self.0.discard_input()
    }
    fn close(&self) {
        self.0.close();
        self.1.pass();
    }
}

fn poll(s: &Stack) -> thread::JoinHandle<()> {
    let host = s.host.clone();
    thread::spawn(move || host.poll())
}
fn halt(s: &Stack, reason: Reason) -> thread::JoinHandle<bool> {
    let host = s.host.clone();
    thread::spawn(move || host.halt(reason))
}

/// Somebody listened, heard iCUE, and got stuck before he could say so. Then iCUE died.
#[test]
fn what_an_older_look_has_heard_does_not_answer_a_newer_question() {
    let s = Stack::new();
    s.clients.running.store(true, SeqCst);
    s.host.poll();
    let icue = s.wire.other_program(&s.first());
    left_behind(&s.first(), 16);
    icue.ask();
    let gate = Gate::on_the_next_look(&s);
    let listen = poll(&s);
    assert!(gate.inside.wait(SECOND));
    s.clients.running.store(false, SeqCst);
    let stop = halt(&s, Reason::Stop);
    thread::sleep(ms(100));
    gate.open.request();
    assert!(listen.join().is_ok() && stop.join().unwrap());
    assert!(!s.is_left() && !s.host.guard.debt.is_open());
}

#[test]
fn what_icue_said_before_it_hung_does_not_count_on_the_way_out() {
    let s = Stack::new();
    s.clients.running.store(true, SeqCst);
    s.host.poll();
    let icue = s.wire.other_program(&s.first());
    icue.ask();
    drop(icue);
    thread::sleep(QUICK.doubtful + ms(100));
    assert!(s.host.halt(Reason::Stop));
    assert!(!s.is_left());
}

/// A doubt that comes up while the last look is under way is not covered by it.
#[test]
fn a_new_doubt_during_the_last_look_needs_another_one() {
    let r = Rig::new();
    let gate = Stop::new();
    *lock(&r.rescue.hangs) = Some(gate.clone());
    let host = r.host.clone();
    let stop = thread::spawn(move || host.halt(Reason::Stop));
    until(|| r.trace.has("rescue"));
    r.board.software.store(true, SeqCst);
    r.host.guard.debt.raise();
    *lock(&r.rescue.hangs) = None;
    gate.request();
    assert!(stop.join().unwrap());
    assert!(r.rescues() >= 2 && !r.owes() && !r.is_left());
}

/// A tool that asks for the firmware, or another noCUE that tries to free the same cooler and fails.
#[test]
fn a_question_or_two_do_not_make_somebody_the_owner() {
    let s = Stack::new();
    left_behind(&s.first(), 12);
    let rescue: Arc<dyn CoolerRescue> = Arc::new(s.wire.connector_for(s.wire.hid.clone()));
    let effort = Effort { time: SECOND * 5, none: Some(SECOND), stuck: SECOND };
    let since = Instant::now();
    let rescue = thread::spawn(move || free(&rescue, move || Which::Silent { patience: ms(500), since }, effort));
    let tool = s.wire.other_program(&s.first());
    for _ in 0..4 {
        tool.say(&[2, 0x13]);
        tool.say(&[1, 3, 0, 2]);
        thread::sleep(ms(60));
    }
    drop(tool);
    assert!(rescue.join().unwrap());
    assert!(!s.is_left());

    // Whatever else comes in, a whole buffer of it.
    for (length, command) in [(3, 5), (65, 0xfa), (65, 0)] {
        left_behind(&s.first(), 12);
        let connector = s.wire.connector_for(s.wire.hid.clone());
        let which = Which::Silent { patience: ms(80), since: Instant::now() };
        assert_eq!(connector.hand_back(which, &fake::limit()), Handback::Listening);
        let mut noise = vec![0; length];
        noise[2] = command;
        for _ in 0..64 {
            s.wire.hid.opened().last().unwrap().queue(noise.clone());
        }
        thread::sleep(ms(100));
        assert_eq!(connector.hand_back(which, &fake::limit()), Handback::Done { rescued: true });
    }
}

/// One cooler cannot be opened, so nobody gets to the end. Meanwhile iCUE dies, and what it said about the other one gets old.
#[test]
fn a_neighbour_who_keeps_everybody_waiting_does_not_keep_old_news_alive() {
    let s = Stack::new();
    let second = s.second();
    let closed = second.info.clone();
    s.unplug(&second);
    lock(&s.wire.hid.extras).push(closed);
    let mut icue = s.icue_on(&[s.first()]);
    let start = Instant::now();
    while start.elapsed() < ms(800) {
        s.host.poll();
        thread::sleep(ms(30));
    }
    icue.hangs();
    while s.is_left() && start.elapsed() < SECOND * 12 {
        s.host.poll();
        thread::sleep(ms(50));
    }
    assert!(!s.is_left(), "after {:?}", start.elapsed());
}

/// Another cooler in the same place, for example a loan. It says itself that it is not the one that was lost.
#[test]
fn a_replacement_does_not_answer_for_the_cooler_that_was_there_before() {
    let mut s = Stack::new();
    s.profile(50, 0);
    s.ticks(1);
    let lost = s.first();
    let other = fake::Controller::at(&lost.info.path, 0x0c32, "ANOTHER");
    s.unplug(&lost);
    s.plug_in(&other);
    s.ticks(1);
    assert_eq!((lost.mode(), other.mode()), (2, 2));
    assert!(!s.host.halt(Reason::Suspend));
    assert_eq!((lost.mode(), other.mode()), (2, 1));
    s.unplug(&other);
    s.plug_in(&lost);
    // Now the other one is missing, and nobody pretends that it has confirmed anything.
    assert!(!s.host.halt(Reason::Suspend));
    assert!(!s.is_left());
}

/// The cooler that is known is safe. While Windows lists the devices it is replaced by one with the same number that is not.
#[test]
fn whatever_can_be_seen_has_to_answer_for_itself() {
    let s = Stack::new();
    let twin = fake::Controller::at("elsewhere", 0x0c32, "ABC123");
    left_behind(&twin, 10);
    s.wire.connect().close();
    let hid = Arc::downgrade(&s.wire.hid);
    let new = twin.clone();
    *lock(&s.wire.hid.on_enumerate) = Some(Arc::new(move || {
        if let Some(hid) = hid.upgrade() {
            *lock(&hid.controllers) = vec![new.clone()];
        }
    }));
    assert!(matches!(s.wire.connector.hand_back(Which::All, &fake::limit()), Handback::Done { .. }));
    assert_eq!((s.first().mode(), twin.mode()), (1, 1));
}

/// This noCUE has never seen a cooler. It has just begun to reset itself, and takes a second and a half.
#[test]
fn a_cooler_that_is_on_its_way_back_is_waited_for() {
    let s = Stack::new();
    let first = s.first();
    left_behind(&first, 18);
    s.unplug(&first);
    let stop = halt(&s, Reason::Stop);
    thread::sleep(ms(1500));
    s.plug_in(&first);
    assert!(stop.join().unwrap());
    assert!(!s.is_left());
    // Where there really is none, nobody waits for long.
    let s = Stack::new();
    s.unplug(&s.first());
    let start = Instant::now();
    assert!(s.host.halt(Reason::Stop));
    assert!(start.elapsed() < SECOND * 4);
}

/// It comes back during a look that takes long. An older look that found nothing must not win.
#[test]
fn an_empty_look_does_not_overrule_one_that_is_still_under_way() {
    let s = Stack::new();
    let first = s.first();
    left_behind(&first, 17);
    s.unplug(&first);
    let (hid, back) = (Arc::downgrade(&s.wire.hid), first.clone());
    let (start, once) = (Instant::now(), AtomicBool::new(false));
    *lock(&s.wire.hid.on_enumerate) = Some(Arc::new(move || {
        if start.elapsed() > ms(400) && !once.swap(true, SeqCst) {
            lock(&hid.upgrade().unwrap().controllers).push(back.clone());
            thread::sleep(ms(1800));
        }
    }));
    let ok = s.host.halt(Reason::Stop);
    assert!(ok && !s.is_left());
}

/// The coolant was at 59 degrees, and the connection broke while the driver was only tidying up after that measurement.
#[test]
fn a_measurement_counts_even_if_the_connection_breaks_right_after_it() {
    let mut s = Stack::new();
    s.profile(50, 0);
    s.ticks(1);
    s.first().temp(590);
    let was_read = AtomicBool::new(false);
    s.wire.hid.first().intercept(move |h, q, r| {
        if q[2] == 8 && r[4] == 0x10 {
            was_read.store(true, SeqCst);
        }
        if was_read.load(SeqCst) && q[2] == 5 && q[5] == 0x21 {
            h.unplugged.store(true, SeqCst);
        }
    });
    s.ticks(1);
    assert!(s.has_alert("coolant-critical") && !s.is_left());
    s.first().temp(510);
    s.ticks(1);
    assert_eq!((s.is_left(), duties(&s.first())), (true, (100, 100)));
}

/// Full speed was reached although nobody got to hear about it. From there it goes down slowly as always.
#[test]
fn full_speed_that_was_not_confirmed_counts_for_the_way_down() {
    let mut s = Stack::new();
    s.profile(50, 0);
    s.ticks(1);
    s.first().temp(590);
    let writes = AtomicUsize::new(0);
    s.wire.hid.first().intercept(move |_, q, r| {
        if q[2..4] == [6, 1] && writes.fetch_add(1, SeqCst) == 0 {
            r.clear();
        }
    });
    s.ticks(1);
    assert!(s.has_alert("coolant-critical"));
    s.first().temp(460);
    s.ticks(1);
    assert_eq!((s.is_left(), duties(&s.first())), (true, (99, 99)));
}

/// It falls back to its own mode before every pass, and undoes every write as well.
#[test]
fn a_cooler_that_keeps_resetting_cannot_hide_that_full_speed_does_not_arrive() {
    let mut s = Stack::new();
    s.ticks(1);
    s.wire.hid.first().intercept(|h, q, _| {
        if q[2..4] == [6, 1] {
            h.undo_duties(10);
        }
    });
    s.first().temp(590);
    for _ in 0..8 {
        s.first().mode.store(1, SeqCst);
        s.ticks(1);
    }
    assert!(s.has_alert("cooler-ignored") && s.has_alert("duty-conflict") && !s.is_left());
    // And neither does a reply that comes too late.
    let mut r = Rig::new();
    r.tick();
    r.board.wrong.store(12, SeqCst);
    r.passes(3);
    assert!(r.has_alert("duty-conflict"));
    r.board.software.store(false, SeqCst);
    let clock = r.clock.clone();
    r.board.on(move |op, _| {
        if op == "read" {
            clock.advance(2000);
        }
        Ok(())
    });
    r.tick();
    assert!(r.has_alert("duty-conflict"));
}

/// It answers, but cannot measure anything. That is not silence: the pump may stand still.
#[test]
fn a_cooler_that_answers_without_a_single_value_is_not_silent() {
    let mut s = Stack::new();
    s.ticks(12);
    let cooler = s.first();
    cooler.edit("temps.read", |p| (p[6], p[9]) = (1, 1));
    cooler.edit("connected.read", |p| p[6..13].fill(2));
    s.wire.hid.first().intercept(|_, q, r| {
        if q[2] == 8 && r[4] == 7 {
            r[8] = 1;
        }
    });
    s.ticks(4);
    assert!(!s.has_alert("pump-silent") && s.has_alert("cooling-failsafe"));
    s.ticks(11);
    assert!(s.has_alert("pump-silent") && !s.has_alert("pump-stopped") && s.is_left());
}

/// The driver accepts a setup command, then stalls until iCUE owns the controller.
/// Returning from that command must not start a fresh sequence of mode commands.
#[test]
fn a_stalled_setup_stays_silent_after_the_supervisor_yields_to_icue() {
    let mut s = Stack::new();
    let gate = Gate::new();
    let hold = gate.clone();
    *lock(&s.wire.hid.filter) = Some(Arc::new(move |h, q, _| {
        if !h.is_foreign() && q[2] == 13 {
            hold.pass();
        }
    }));
    s.start();
    assert!(gate.inside.wait(SECOND * 2));
    let run = s.host.active().unwrap();
    let icue = s.icue();
    let before = s.sent();
    let handoff = poll(&s);
    let cancelled = run.stop.wait(SECOND * 2);
    gate.open.request();
    assert!(cancelled && handoff.join().is_ok());
    assert_eq!(s.sent(), before, "the old setup must not query or change iCUE's mode");
    assert!(s.is_left());
    icue.ends();
}

/// It took the cooler a moment before noCUE noticed that it is there.
#[test]
fn an_icue_that_has_the_cooler_already_does_not_lose_it() {
    let mut s = Stack::new();
    s.runs();
    let icue = s.icue();
    thread::sleep(ms(120));
    s.host.poll();
    let before = s.sent();
    for _ in 0..5 {
        s.host.poll();
        thread::sleep(ms(60));
    }
    assert!(s.is_left() && s.sent() == before);
    assert!(!s.wire.hid.opened().iter().filter(|h| !h.is_foreign()).any(|h| h.sent().iter().any(|q| q[2..6] == [1, 3, 0, 1])));
    assert_eq!(s.hub.capture().cooling, CoolingStatus::Blocked);
    icue.ends();
}

/// The usual thread is stuck in Windows, the handle that is open is dead, and the console window is being closed.
#[test]
fn a_second_thread_steps_in_when_the_first_one_is_stuck() {
    for reason in [Reason::ConsoleClose, Reason::Suspend, Reason::Stop] {
        let mut s = Stack::new();
        s.profile(50, 0);
        s.runs();
        let gate = Gate::on_the_next_look(&s);
        let routine = poll(&s);
        assert!(gate.inside.wait(SECOND));
        s.wire.hid.first().unplugged.store(true, SeqCst);
        let start = Instant::now();
        assert!(s.host.halt(reason), "{reason:?}");
        assert!(start.elapsed() < reason.budget() + ms(200) && !s.is_left());
        gate.open.request();
        assert!(routine.join().is_ok());
    }
}

/// Windows never comes back with the list of devices, for nobody. The place of this one is known.
#[test]
fn the_watchdog_needs_no_list_of_devices_for_a_cooler_it_knows() {
    let mut s = Stack::new();
    s.profile(50, 0);
    s.ticks(1);
    assert_eq!(duties(&s.first()), (0, 50));
    let open = Stop::new();
    let gate = open.clone();
    *lock(&s.wire.hid.on_enumerate) = Some(Arc::new(move || _ = gate.wait(SECOND * 9)));
    s.host.guard.alarm();
    assert_eq!(s.first().mode(), 1);
    open.request();
}

#[test]
fn a_stalled_scan_in_another_family_cannot_interrupt_listening() {
    let known = fake::Rig::new();
    known.connect().close();
    assert_eq!(known.controller.mode(), 2);
    let other = fake::Rig::new();
    lock(&other.hid.controllers).clear();
    let cooler = known.controller.clone();
    *lock(&other.hid.on_enumerate) = Some(Arc::new(move || {
        let start = Instant::now();
        while cooler.mode() == 2 && start.elapsed() < ms(800) {
            thread::sleep(ms(5));
        }
        assert_eq!(cooler.mode(), 1, "the first family still needs to finish listening and release its cooler");
    }));
    let rescue = crate::everyone::Everyone::new(vec![Arc::new(known.connector.clone()), Arc::new(other.connector.clone())]);
    let since = Instant::now();
    let result = rescue.hand_back(Which::Silent { since, patience: ms(150) }, &Limit::time_only(SECOND));
    assert_eq!(result, Handback::Done { rescued: true });
    assert!(since.elapsed() >= ms(150));
    assert_eq!(known.controller.mode(), 1);
}

/// noCUE's loop is stuck, iCUE has started since and has the cooler. Nobody has noticed, because whoever should is stuck as well.
#[test]
fn the_watchdog_hears_for_itself_who_has_the_cooler() {
    let mut s = Stack::new();
    s.ticks(1);
    let icue = s.icue();
    s.host.guard.alarm();
    assert!(s.trace.has("exit") && s.is_left());
    icue.ends();
}

/// A tool that shows temperatures asks for them all the time. There is no iCUE, so it is nobody's.
#[test]
fn the_watchdog_does_not_take_a_tool_for_the_owner() {
    let mut s = Stack::new();
    s.ticks(1);
    let tool = s.icue();
    s.host.guard.saw_icue(Instant::now(), Some(false));
    s.host.guard.alarm();
    assert!(s.trace.has("exit") && !s.is_left());
    drop(tool);
}

/// Closing the handle that it has listened with takes as long as Windows likes. The cooler does not have to wait for that.
#[test]
fn the_watchdog_tidies_up_after_it_has_freed_the_cooler() {
    let gate = Gate::new();
    let wire = Arc::new(fake::Rig::new());
    let s = Stack::with(wire.clone(), Arc::new(Faulty { hid: wire.hid.clone(), close: gate.clone(), is_mute: Arc::default() }));
    left_behind(&s.first(), 0);
    let host = s.host.clone();
    let alarm = thread::spawn(move || host.guard.alarm());
    assert!(gate.inside.wait(SECOND * 3));
    assert!(!s.is_left());
    // Somebody else confirms it meanwhile.
    assert!(alarm.join().is_ok() && s.trace.has("exit"));
    gate.open.request();
}

/// Nobody has to know whether iCUE runs before noCUE gives back what it has itself.
#[test]
fn a_process_list_that_hangs_costs_a_sleep_no_time() {
    let mut s = Stack::new();
    s.runs();
    let gate = Stop::new();
    *lock(&s.clients.hangs) = Some(gate.clone());
    let start = Instant::now();
    assert!(s.host.halt(Reason::Suspend));
    assert!(start.elapsed() < SECOND && !s.is_left());
    // Without a loop it matters, but nobody waits for long.
    left_behind(&s.first(), 15);
    let start = Instant::now();
    assert!(s.host.halt(Reason::Shutdown));
    assert!(start.elapsed() < SECOND * 3 && !s.is_left());
    gate.request();
}

/// The user has pressed Close iCUE, that takes its time, and the PC goes to sleep.
#[test]
fn a_sleep_does_not_wait_for_icue_to_be_closed() {
    for (find, gone) in [(ms(1500), Duration::ZERO), (Duration::ZERO, ms(1500))] {
        let s = Stack::new();
        *lock(&s.clients.slow_close) = (find, gone);
        let mut icue = s.icue();
        listens(&s);
        icue.hangs();
        let host = s.host.clone();
        let close = thread::spawn(move || host.close_icue());
        until(|| s.clients.trace.has(if gone.is_zero() { "find" } else { "close" }));
        let start = Instant::now();
        assert!(s.host.halt(Reason::Suspend));
        assert!(start.elapsed() < SECOND * 2 && !s.is_left());
        // Whoever was not ended by then is left alone.
        assert!(!close.join().unwrap());
        assert_eq!(s.clients.running.load(SeqCst), gone.is_zero());
    }
}

/// The keeper has just seen that nobody is there. Then the PC sleeps, wakes up, and iCUE is there.
#[test]
fn what_was_true_before_a_sleep_does_not_start_anything_after_it() {
    let mut s = Stack::new();
    assert!(s.host.start(s.fleet.take().unwrap()).is_ok());
    assert!(s.host.halt(Reason::Suspend));
    let gate = Stop::new();
    *lock(&s.clients.hangs) = Some(gate.clone());
    let looks = s.clients.trace.count("look");
    let old = poll(&s);
    until(|| s.clients.trace.count("look") > looks);
    let icue = s.icue();
    s.host.resume();
    *lock(&s.clients.hangs) = None;
    let before = s.sent();
    gate.request();
    assert!(old.join().is_ok());
    assert!(s.host.active().is_none());
    listens(&s);
    assert!(s.is_left() && s.sent() == before);
    icue.ends();
}

/// The cooler hears every command, but what it answers gets lost. Nobody can be sure of it then, but it must have been told.
#[test]
fn a_cooler_that_nobody_hears_is_told_all_the_same() {
    for (is_new, alarm) in [(true, false), (true, true), (false, false), (false, true)] {
        let wire = Arc::new(fake::Rig::new());
        wire.controller.temp(300);
        let faults = Faulty { hid: wire.hid.clone(), close: Gate::new(), is_mute: Arc::default() };
        faults.close.used.store(true, SeqCst);
        let is_mute = faults.is_mute.clone();
        let mut s = Stack::with(wire, Arc::new(faults));
        s.profile(50, 0);
        left_behind(&s.first(), 0);
        if is_new {
            is_mute.store(true, SeqCst);
            s.start();
            // It takes control before it finds out that nothing comes back.
            until(|| !s.is_left());
            left_behind(&s.first(), 0);
        } else {
            s.runs();
            is_mute.store(true, SeqCst);
        }
        if alarm {
            s.host.guard.alarm();
        } else {
            assert!(!s.host.halt(Reason::ConsoleClose));
        }
        assert!(!s.is_left(), "new {is_new}, alarm {alarm}");
    }
}

/// The same, but it stays that way. Taking it again and again would put it back in software mode each time, with fans that stand still.
#[test]
fn a_cooler_that_does_not_answer_is_not_taken_again() {
    let wire = Arc::new(fake::Rig::new());
    wire.controller.temp(300);
    let faults = Faulty { hid: wire.hid.clone(), close: Gate::new(), is_mute: Arc::default() };
    faults.close.used.store(true, SeqCst);
    let is_mute = faults.is_mute.clone();
    let mut s = Stack::with(wire, Arc::new(faults));
    s.profile(50, 0);
    s.ticks(1);
    assert_eq!(duties(&s.first()), (0, 50));
    let taken = |s: &Stack| {
        let handles = s.wire.hid.opened();
        handles.iter().map(|h| h.sent().iter().filter(|q| q[2..6] == [1, 3, 0, 2]).count()).sum::<usize>()
    };
    let before = taken(&s);
    is_mute.store(true, SeqCst);
    s.ticks(4);
    assert!(!s.is_left() && taken(&s) == before);
    assert!(s.has_alert("release-failed"));
    assert_eq!(s.asks_the_others(), Handback::Failed);
    assert!(!s.has_alert("other-cooler"), "there is only one");
    // It answers again.
    is_mute.store(false, SeqCst);
    s.ticks(2);
    assert!(s.is_left() && s.hub.capture().cooling == CoolingStatus::Normal && s.hub.capture().alerts.is_empty());
}

/// iCUE has the first one, and the second one does not want to go back.
#[test]
fn the_watchdog_leaves_a_cooler_with_icue_although_its_neighbour_does_not_follow() {
    let s = Stack::new();
    let second = s.second();
    let icue = s.icue_on(&[s.first()]);
    left_behind(&second, 12);
    second.ignore_mode.store(true, SeqCst);
    s.host.guard.alarm();
    assert!(s.trace.has("exit") && s.is_left());
    let ours = |cooler: &fake::Controller| -> usize {
        s.wire.hid.opened().iter().filter(|h| !h.is_foreign() && h.belongs_to(cooler)).map(|h| h.sent().len()).sum()
    };
    assert!(ours(&second) > 0 && ours(&s.first()) == 0);
    icue.ends();
}

/// Closing a handle takes as long as Windows likes. noCUE controls nothing any more by then.
#[test]
fn a_handle_that_does_not_close_does_not_make_nocue_the_owner() {
    let gate = Gate::new();
    // The first one that is closed is the one of the look before the loop. That one is quick.
    gate.used.store(true, SeqCst);
    let wire = Arc::new(fake::Rig::new());
    wire.controller.temp(300);
    let mut s = Stack::with(wire.clone(), Arc::new(Faulty { hid: wire.hid.clone(), close: gate.clone(), is_mute: Arc::default() }));
    s.profile(50, 0);
    s.runs();
    s.first().ignore_mode.store(true, SeqCst);
    gate.used.store(false, SeqCst);
    s.clients.running.store(true, SeqCst);
    let conflict = poll(&s);
    assert!(gate.inside.wait(SECOND * 2));
    assert!(conflict.join().is_ok() && s.is_left());
    s.first().ignore_mode.store(false, SeqCst);
    let start = Instant::now();
    while s.is_left() {
        assert!(start.elapsed() < SECOND * 4);
        s.host.poll();
        thread::sleep(ms(30));
    }
    // Although the old handle is still there, everybody knows that the cooler is safe.
    assert!(!gate.open.is_requested() && !s.host.guard.debt.is_open());
    gate.open.request();
}

/// The loop is stuck in the very command that takes control, and Windows carries it out after the watchdog has looked for the last time.
#[test]
fn a_command_that_gets_through_late_does_not_win_against_the_watchdog() {
    let mut s = Stack::new();
    let (sent, deliver, done, end) = (Stop::new(), Stop::new(), Stop::new(), Stop::new());
    let (is_sent, go, is_done, over) = (sent.clone(), deliver.clone(), done.clone(), end.clone());
    let first = AtomicBool::new(true);
    *lock(&s.wire.hid.filter) = Some(Arc::new(move |h, q, _| {
        if q[2..6] == [1, 3, 0, 2] && first.swap(false, SeqCst) {
            // The fake has carried it out already. Windows takes longer.
            h.set_mode(1);
            is_sent.request();
            go.wait(SECOND * 4);
            h.set_mode(2);
            is_done.request();
            over.wait(SECOND * 5);
            h.unplugged.store(true, SeqCst);
        }
    }));
    let (waits, go, is_done) = (sent.clone(), deliver.clone(), done.clone());
    *lock(&s.wire.hid.on_enumerate) = Some(Arc::new(move || {
        // Between the first look of the watchdog and the end of the process.
        if waits.is_requested() {
            go.request();
            is_done.wait(SECOND * 2);
        }
    }));
    s.start();
    assert!(sent.wait(SECOND * 2));
    s.host.guard.alarm();
    assert!(s.trace.has("exit") && !s.is_left());
    end.request();
}

/// The service has lost its cooler and says so. The command that stops it has never seen one.
#[test]
#[cfg(windows)]
fn stopping_a_service_that_has_lost_its_cooler_is_no_success() {
    struct Service(Trace);
    impl crate::scm::Stoppable for Service {
        fn halt(&self) -> Result<bool, String> {
            Ok(false)
        }
        fn enable(&self, on: bool) -> Result<(), String> {
            self.0.push(if on { "enable" } else { "disable" });
            Ok(())
        }
        fn run(&self) -> Result<(), String> {
            self.0.push("run");
            Ok(())
        }
    }
    let s = Stack::new();
    let lost = s.first();
    left_behind(&lost, 0);
    s.unplug(&lost);
    let stop = || {
        let service = Service(Trace::default());
        let rescue: Arc<dyn CoolerRescue> = Arc::new(s.wire.connector_for(s.wire.hid.clone()));
        let is_safe = |must_be_there: bool| {
            let none = (!must_be_there).then_some(ms(200));
            free(&rescue, || Which::All, Effort { time: ms(700), none, stuck: ms(400) })
        };
        (crate::scm::stop_with(&service, false, is_safe), service.0.all())
    };
    assert_eq!(stop(), (Ok(false), vec!["disable".into(), "enable".into(), "run".into()]));
    s.plug_in(&lost);
    assert_eq!(stop(), (Ok(true), vec!["disable".into()]));
    assert!(!s.is_left());
}

/// The loop has asked for all coolers and has not waited for the answer. By now iCUE has them.
#[test]
fn a_question_that_nobody_waits_for_is_not_asked() {
    let r = Rig::new();
    let gate = Stop::new();
    *lock(&r.rescue.hangs) = Some(gate.clone());
    let care = r.host.care.clone();
    let routine = thread::spawn(move || care.look(Ask::Others, || false));
    until(|| r.trace.has("others"));
    assert_eq!(r.host.care.look(Ask::All, || true), Handback::Failed);
    r.board.software.store(true, SeqCst);
    r.rescue.heard.store(true, SeqCst);
    let care = r.host.care.clone();
    let listener = thread::spawn(move || care.look(Ask::Silent(SECOND), || false));
    thread::sleep(ms(30));
    *lock(&r.rescue.hangs) = None;
    gate.request();
    assert!(routine.join().is_ok());
    assert_eq!(listener.join().unwrap(), Handback::Controlled);
    assert!(r.is_left());
    assert_eq!(r.trace.all(), ["others", "listen"]);
}
/// The PC has only dozed, and the loop has its cooler again. Whoever was still looking for it before that must not take it away.
#[test]
fn nobody_goes_on_looking_when_nobody_waits_for_it() {
    let r = Rig::new();
    r.rescue.fails.store(true, SeqCst);
    r.guard();
    assert!(!r.host.guard.rescue(ms(100)));
    assert_eq!(r.host.care.settle(Ask::All, Instant::now() + ms(100)), Handback::Failed);
    let looks = r.trace.count("rescue");
    assert!(looks > 2 && lock(&r.rescue.limits).iter().all(|time| *time <= ms(100)));
    thread::sleep(ms(150));
    assert!(r.trace.count("rescue") <= looks + 1);
}
/// Everybody gets the answer to his own question.
#[test]
fn nobody_gets_the_answer_of_somebody_else() {
    let r = Rig::new();
    let gate = Stop::new();
    *lock(&r.rescue.hangs) = Some(gate.clone());
    let care = r.host.care.clone();
    let others = thread::spawn(move || care.look(Ask::Others, || false));
    until(|| r.trace.has("others"));
    r.board.software.store(true, SeqCst);
    let care = r.host.care.clone();
    let all = thread::spawn(move || care.look(Ask::All, || false));
    thread::sleep(ms(30));
    *lock(&r.rescue.hangs) = None;
    gate.request();
    assert_eq!(others.join().unwrap(), Handback::Done { rescued: false });
    assert_eq!(all.join().unwrap(), Handback::Done { rescued: true });
    assert_eq!(r.trace.all(), ["others", "rescue"]);
}

/// iCUE has hung since the last look, and the cooler does not want to go back. Nobody had a doubt until then.
#[test]
fn a_look_that_keeps_failing_beside_icue_becomes_an_alarm() {
    let s = Stack::new();
    s.host.poll();
    s.clients.running.store(true, SeqCst);
    s.host.poll();
    left_behind(&s.first(), 11);
    s.first().ignore_mode.store(true, SeqCst);
    s.clock.advance(31_000);
    let start = Instant::now();
    while !s.has_alert("release-failed") {
        assert!(start.elapsed() < SECOND * 8);
        s.host.poll();
        thread::sleep(ms(30));
    }
    assert!(s.host.guard.debt.is_open());
    s.first().ignore_mode.store(false, SeqCst);
    while s.is_left() || s.has_alert("release-failed") {
        assert!(start.elapsed() < SECOND * 12);
        s.host.poll();
        thread::sleep(ms(30));
    }
}

/// It had two coolers, and one of them was not there when iCUE ended.
#[test]
fn whatever_icue_had_is_missed_when_icue_is_gone() {
    let s = Stack::new();
    let second = s.second();
    s.host.poll();
    assert!(!s.host.guard.debt.is_open());
    // Too short for anybody to hear it.
    s.clients.running.store(true, SeqCst);
    s.host.poll();
    left_behind(&second, 16);
    s.unplug(&second);
    s.clients.running.store(false, SeqCst);
    s.host.poll();
    assert!(s.host.guard.debt.is_open() && s.has_alert("release-failed"));
    assert!(!s.host.halt(Reason::Suspend));
    s.plug_in(&second);
    assert!(s.host.halt(Reason::Stop));
    assert_eq!(second.mode(), 1);
}
