// SPDX-License-Identifier: GPL-3.0-or-later
//! Who controls the cooler, and what it is left with when that changes.
use super::*;

macro_rules! handoff {
    ($name:ident,$reason:ident) => {
        #[test]
        fn $name() {
            let mut r = Rig::new();
            r.start();
            until(|| r.trace.has("target"));
            assert!(r.is_left() && r.owes());
            assert!(r.host.halt(Reason::$reason));
            assert!(!r.is_left() && !r.owes());
            until(|| r.trace.has("dispose"));
            // First through the handle that is open, then every cooler is asked through another one.
            let calls = r.trace.all();
            assert!(calls.iter().position(|s| s == "onboard") < calls.iter().position(|s| s == "rescue"));
            assert_eq!((r.trace.count("onboard"), r.trace.count("rescue")), (1, 1));
            assert!(!r.trace.has("exit") && !r.host.failed.load(SeqCst));
            assert!(!r.has_alert("release-failed"));
        }
    };
}
handoff!(normal_stop, Stop);
handoff!(system_shutdown, Shutdown);
handoff!(console_close, ConsoleClose);
handoff!(sleep, Suspend);
handoff!(unhandled_error, Crash);

#[test]
fn another_owner() {
    let mut r = Rig::new();
    r.start();
    until(|| r.trace.has("target"));
    r.clients.running.store(true, SeqCst);
    r.host.poll();
    assert!(!r.is_left() && !r.owes());
    until(|| r.trace.has("dispose"));
    assert_eq!(r.state().cooling, CoolingStatus::Blocked);
    assert!(r.has_alert("icue-running"));
    // Then it is iCUE's, and nobody touches it.
    r.board.software.store(true, SeqCst);
    r.rescue.heard.store(true, SeqCst);
    let calls = r.trace.all().len();
    for _ in 0..29 {
        r.clock.advance(1000);
        r.host.poll();
    }
    assert_eq!(r.trace.all().len(), calls);
    // Not even on the way out. It only listens once more.
    assert!(r.host.halt(Reason::Stop));
    assert!(r.is_left() && r.trace.all().len() == calls + 1);
    r.trace.tail(&["listen"]);
}

macro_rules! fail_handoff {
    ($name:ident,$op:literal) => {
        #[test]
        fn $name() {
            let mut r = Rig::new();
            r.board.ignore_release.store($op == "wrong", SeqCst);
            r.board.on(|op, _| if op == $op { Err(DeviceError::lost("gone")) } else { Ok(()) });
            r.start();
            until(|| r.trace.has("target"));
            assert!(r.host.halt(Reason::Stop));
            until(|| r.trace.has("dispose"));
            assert!(r.trace.has("rescue") && !r.trace.has("exit"));
            assert!(!r.is_left() && !r.owes());
        }
    };
}
fail_handoff!(failed_set_onboard, "onboard");
fail_handoff!(incorrect_readback, "wrong");

/// Neither handle gets through to the cooler.
fn unreachable(r: &Rig) {
    r.board.ignore_release.store(true, SeqCst);
    r.rescue.fails.store(true, SeqCst);
}

#[test]
fn a_failed_handoff_raises_an_alarm_and_goes_on_trying_beside_icue() {
    let mut r = Rig::new();
    unreachable(&r);
    r.start();
    until(|| r.trace.has("target"));
    r.clients.running.store(true, SeqCst);
    r.host.poll();
    assert!(r.is_left() && r.owes());
    assert!(r.state().alerts.iter().any(|a| a.code == "release-failed" && a.level == AlertLevel::Critical));
    let tries = r.trace.count("listen");
    for _ in 0..20 {
        r.clock.advance(1000);
        r.host.poll();
        r.looks(2);
    }
    // It is still alive after 20 seconds, because nothing is stuck.
    assert!(r.trace.count("listen") >= tries + 20 && !r.trace.has("exit"));
    // The cooler answers again, and nobody talks to it.
    r.rescue.fails.store(false, SeqCst);
    r.host.poll();
    assert!(!r.is_left() && !r.owes() && !r.has_alert("release-failed"));
    let calls = r.trace.all().len();
    r.host.poll();
    r.looks(URGENT);
    assert_eq!(r.trace.all().len(), calls);
    assert!(r.host.halt(Reason::Stop));
}

/// iCUE has taken over by the time the cooler answers again. That settles it as well.
#[test]
fn an_unconfirmed_handoff_ends_when_icue_is_heard_to_control_the_cooler() {
    let mut r = Rig::new();
    unreachable(&r);
    r.start();
    until(|| r.trace.has("target"));
    r.clients.running.store(true, SeqCst);
    r.host.poll();
    r.rescue.fails.store(false, SeqCst);
    r.rescue.heard.store(true, SeqCst);
    r.host.poll();
    assert!(r.is_left() && !r.owes() && !r.has_alert("release-failed"));
    // The watchdog of the old run is not armed any more.
    r.looks(URGENT + 1);
    assert!(!r.trace.has("exit"));
    assert!(r.host.halt(Reason::Stop) && r.is_left());
}

/// iCUE runs and somebody stops noCUE, but nobody has confirmed yet that the cooler is iCUE's.
#[test]
fn every_way_out_settles_an_open_handoff_beside_icue() {
    for reason in [Reason::Stop, Reason::Suspend, Reason::Shutdown] {
        let mut r = Rig::new();
        unreachable(&r);
        r.start();
        until(|| r.trace.has("target"));
        r.clients.running.store(true, SeqCst);
        r.host.poll();
        r.rescue.fails.store(false, SeqCst);
        assert!(r.host.halt(reason));
        assert!(!r.is_left() && !r.owes() && !r.host.failed.load(SeqCst));
    }
}

/// This noCUE does not know how the last one left the cooler, and iCUE runs. Or somebody with its name.
#[test]
fn a_new_process_listens_whether_icue_really_controls_the_cooler() {
    for heard in [false, true] {
        let r = Rig::new();
        r.board.software.store(true, SeqCst);
        r.clients.running.store(true, SeqCst);
        r.rescue.heard.store(heard, SeqCst);
        r.host.poll();
        assert_eq!(r.trace.all(), ["listen"]);
        assert_eq!(r.is_left(), heard);
        assert!(!r.owes());
        // After that it has a look now and then.
        r.host.poll();
        r.clock.advance(9_000);
        r.host.poll();
        assert_eq!(r.trace.count("listen"), 1);
        // iCUE hangs.
        r.board.software.store(true, SeqCst);
        r.rescue.heard.store(false, SeqCst);
        r.clock.advance(1000);
        r.host.poll();
        assert_eq!(r.trace.count("listen"), 2);
        assert!(!r.is_left());
        assert_eq!(r.state().cooling, CoolingStatus::Blocked);
    }
}

#[test]
fn a_process_list_that_cannot_be_read_means_to_stay_away_and_to_listen() {
    let mut r = Rig::new();
    r.start();
    until(|| r.trace.has("target"));
    r.clients.unknown.store(true, SeqCst);
    r.host.poll();
    assert!(r.host.active().is_none() && !r.is_left());
    r.board.software.store(true, SeqCst);
    assert!(r.host.halt(Reason::Suspend));
    r.clients.unknown.store(false, SeqCst);
}

#[test]
fn a_sleep_that_cannot_hand_back_says_so_and_goes_on_trying_until_the_pc_is_really_asleep() {
    let mut r = Rig::new();
    unreachable(&r);
    r.start();
    until(|| r.trace.has("target"));
    let start = Instant::now();
    assert!(!r.host.halt(Reason::Suspend));
    assert!(start.elapsed() < ms(2000));
    assert!(r.host.failed.load(SeqCst) && r.owes() && !r.trace.has("exit"));
    r.host.poll();
    assert!(r.is_left() && r.has_alert("release-failed"));
    r.rescue.fails.store(false, SeqCst);
    r.host.poll();
    assert!(!r.is_left() && !r.owes() && !r.has_alert("release-failed"));
    assert!(r.host.active().is_none());
    // And in the morning everything is as always.
    r.host.resume();
    until(|| {
        r.host.poll();
        r.trace.count("target") >= 2
    });
    assert!(r.host.halt(Reason::Stop));
    assert!(!r.host.failed.load(SeqCst) && !r.is_left());
}

/// One that wants noCUE to stop has more time than a PC that goes to sleep.
#[test]
fn a_stop_waits_for_a_cooler_that_is_away_for_a_moment() {
    let mut r = Rig::new();
    unreachable(&r);
    r.start();
    until(|| r.trace.has("target"));
    let rescue = r.rescue.clone();
    let later = thread::spawn(move || {
        thread::sleep(ms(2500));
        rescue.fails.store(false, SeqCst);
    });
    assert!(r.host.halt(Reason::Stop));
    assert!(!r.is_left() && !r.trace.has("exit"));
    assert!(later.join().is_ok());
}

#[test]
fn a_new_process_does_not_believe_in_an_onboard_mode_nobody_checked() {
    for reason in [Reason::Stop, Reason::Suspend, Reason::Shutdown, Reason::Crash] {
        let r = Rig::new();
        r.board.software.store(true, SeqCst);
        assert!(r.host.halt(reason));
        assert!(!r.is_left());
    }
}

/// Windows said that the PC goes to sleep, and then it did not. Or it takes its time.
#[test]
fn somebody_has_a_look_now_and_then_even_if_the_pc_should_be_asleep() {
    let mut r = Rig::new();
    r.start();
    until(|| r.trace.has("target"));
    assert!(r.host.halt(Reason::Suspend));
    until(|| r.trace.has("dispose"));
    r.host.poll();
    r.board.software.store(true, SeqCst);
    r.clock.advance(31_000);
    r.host.poll();
    assert!(!r.is_left() && r.host.active().is_none());
}

/// Its last command was stuck in the driver for seconds, and somebody else has the cooler by now.
#[test]
fn a_loop_that_comes_back_too_late_says_nothing_more() {
    let mut r = Rig::new();
    let (gate, hold) = (Stop::new(), Arc::<AtomicBool>::default());
    let (wait, holds) = (gate.clone(), hold.clone());
    r.board.on(move |op, _| {
        if op == "read" && holds.load(SeqCst) {
            wait.wait(ms(6000));
        }
        Ok(())
    });
    r.start();
    until(|| r.trace.has("target"));
    hold.store(true, SeqCst);
    let reads = r.trace.count("read");
    until(|| r.trace.count("read") > reads);
    assert!(!r.host.halt(Reason::Suspend));
    assert!(!r.is_left());
    r.clients.running.store(true, SeqCst);
    r.rescue.heard.store(true, SeqCst);
    r.board.software.store(true, SeqCst);
    gate.request();
    until(|| r.trace.has("dispose"));
    assert!(r.is_left() && !r.trace.has("onboard"), "{:?}", r.trace.all());
}

/// The disk is slow, or there is no loop for another reason. The cooler does not have to wait for that.
#[test]
fn the_cooler_is_looked_after_before_there_is_a_loop() {
    let r = Rig::new();
    r.board.software.store(true, SeqCst);
    r.host.poll();
    assert!(!r.is_left() && !r.owes() && r.host.active().is_none());
    assert_eq!(r.trace.all(), ["rescue"]);
    r.host.poll();
    assert_eq!(r.trace.count("rescue"), 1);
}

#[test]
fn a_start_that_gets_stuck_ends_after_a_minute() {
    let r = Rig::new();
    r.guard();
    r.host.poll();
    let looks = |n| {
        for _ in 0..n {
            // Everybody else is well.
            r.host.guard.keeper.beat();
            r.looks(1);
        }
    };
    looks(CALM - 1);
    assert!(!r.trace.has("exit"));
    looks(1);
    // Nobody rescues a cooler that is safe. It could be iCUE's.
    r.trace.tail(&["rescue", "exit"]);
    thread::sleep(ms(50));
    assert_eq!(r.trace.count("rescue"), 1);
}

/// The very first look at the processes does not come back.
#[test]
fn a_keeper_that_gets_stuck_ends_the_process_and_frees_the_cooler() {
    let r = Rig::new();
    r.board.software.store(true, SeqCst);
    r.guard();
    r.host.guard.keeper.beat();
    r.looks(URGENT - 1);
    assert!(!r.trace.has("exit") && r.is_left());
    r.looks(1);
    r.trace.tail(&["rescue", "exit"]);
    assert!(!r.is_left());
}

#[test]
fn whoever_asks_the_coolers_is_watched_too() {
    let r = Rig::new();
    let gate = Stop::new();
    *lock(&r.rescue.hangs) = Some(gate.clone());
    r.guard();
    let start = Instant::now();
    r.host.poll();
    assert!(start.elapsed() < SECOND * 3, "nobody else waits for that");
    assert!(r.owes());
    // Only one thread is stuck, however often somebody asks.
    r.host.poll();
    assert_eq!(r.trace.count("rescue"), 1);
    // Time goes on for all of them, but only that one is late.
    *lock(&r.rescue.hangs) = None;
    for _ in 0..URGENT {
        r.host.guard.keeper.beat();
        r.looks(1);
    }
    // The watchdog has somebody of its own.
    r.trace.tail(&["rescue", "rescue", "rescue", "exit"]);
    gate.request();
}

#[test]
fn an_old_handle_that_never_closes_ends_the_process_after_a_while() {
    let mut r = Rig::new();
    let gate = Stop::new();
    let blocker = gate.clone();
    r.board.on(move |op, _| {
        if op == "dispose" {
            blocker.wait(ms(6000));
        }
        Ok(())
    });
    r.start();
    until(|| r.trace.has("target"));
    assert!(r.host.halt(Reason::Suspend));
    until(|| r.trace.has("dispose"));
    r.host.resume();
    // Nothing is at risk, so there is time.
    for _ in 0..CALM - 1 {
        r.host.poll();
        r.looks(1);
    }
    assert!(!r.trace.has("exit") && r.host.active().is_none());
    r.looks(1);
    assert!(r.trace.has("exit") && !r.is_left());
    gate.request();
}

/// Its loop does not come back from the driver. What it has sent may still take effect, so nobody says that all is well.
#[test]
fn a_loop_that_is_stuck_while_handing_back_ends_the_process() {
    for reason in [Reason::Shutdown, Reason::Suspend] {
        let mut r = Rig::new();
        let gate = Stop::new();
        let blocker = gate.clone();
        r.board.on(move |op, _| {
            if op == "onboard" {
                blocker.wait(ms(9000));
            }
            Ok(())
        });
        r.start();
        until(|| r.trace.has("target"));
        let start = Instant::now();
        assert!(!r.host.halt(reason));
        let elapsed = start.elapsed();
        assert!(elapsed < if reason == Reason::Suspend { ms(2000) } else { ms(3700) }, "{elapsed:?}");
        assert!(r.trace.has("rescue") && !r.is_left());
        // The PC sleeps now. If it does not, the watchdog ends the process.
        assert_eq!(r.trace.has("exit"), reason == Reason::Shutdown);
        r.looks(URGENT);
        assert!(r.trace.has("exit"));
        gate.request();
    }
}

macro_rules! stalled {
    ($name:ident,$op:literal) => {
        #[test]
        fn $name() {
            let mut r = Rig::new();
            let gate = Stop::new();
            let blocker = gate.clone();
            r.board.on(move |op, _| {
                if op == $op {
                    blocker.wait(ms(6000));
                }
                Ok(())
            });
            r.start();
            until(|| r.trace.has($op));
            for _ in 0..URGENT - 1 {
                r.host.guard.keeper.beat();
                r.looks(1);
            }
            assert!(!r.trace.has("rescue"));
            r.looks(1);
            // Twice, because a command that was stuck could still get through after the first time. There is no iCUE to listen to.
            r.trace.tail(&["rescue", "rescue", "exit"]);
            assert!(!r.is_left());
            r.looks(3);
            gate.request();
            assert_eq!((r.trace.count("listen"), r.trace.count("rescue"), r.trace.count("exit")), (0, 2, 1));
        }
    };
}
/// For an alarm that is over soon although nobody can help.
const HASTY: Patience = Patience { short: ms(150), doubtful: ms(200), usual: ms(300) };

stalled!(watchdog_connect, "connect");
stalled!(watchdog_software, "software");
stalled!(watchdog_full, "full");
stalled!(watchdog_mode, "mode");
stalled!(watchdog_read, "read");
stalled!(watchdog_target, "target");

#[test]
fn watchdog_needs_neither_a_lock_nor_a_returning_rescue() {
    let r = Rig::with(HASTY);
    let gate = Stop::new();
    *lock(&r.rescue.hangs) = Some(gate.clone());
    r.guard();
    r.host.guard.loops[0].beat();
    let _held = lock(&r.hub.settings);
    let start = Instant::now();
    r.looks(URGENT);
    let elapsed = start.elapsed();
    gate.request();
    // Both rescuers are stuck by then, and nobody asks a third time.
    assert!(elapsed < ms(2800), "{elapsed:?}");
    r.trace.tail(&["listen", "listen", "exit"]);
}
#[test]
fn watchdog_survives_a_rescue_panic() {
    let r = Rig::new();
    r.rescue.panics.store(true, SeqCst);
    r.guard();
    r.host.guard.loops[0].beat();
    r.looks(URGENT);
    assert!(r.trace.has("rescue"));
    r.trace.tail(&["exit"]);
}
/// A rescuer who is stuck does not keep the next one from it.
#[test]
fn the_watchdog_has_more_than_one_rescuer() {
    let r = Rig::new();
    r.board.software.store(true, SeqCst);
    let gate = Stop::new();
    *lock(&r.rescue.hangs) = Some(gate.clone());
    r.guard();
    assert!(!r.host.guard.rescue(ms(50)));
    *lock(&r.rescue.hangs) = None;
    r.host.guard.alarm();
    assert!(!r.is_left());
    r.trace.tail(&["rescue", "listen", "rescue", "exit"]);
    gate.request();
}
/// It gets stuck in the middle of the alarm. The process does not end before the other one has had his turn.
#[test]
fn a_rescuer_that_gets_stuck_during_an_alarm_is_replaced() {
    for is_alone in [false, true] {
        let r = Rig::new();
        r.board.software.store(true, SeqCst);
        r.guard();
        if is_alone {
            r.host.guard.saw_icue(Instant::now(), Some(false));
        }
        let gate = Stop::new();
        *lock(&r.rescue.hangs) = Some(gate.clone());
        let h = r.host.clone();
        let alarm = thread::spawn(move || h.guard.alarm());
        until(|| r.trace.has(if is_alone { "rescue" } else { "listen" }));
        *lock(&r.rescue.hangs) = None;
        assert!(alarm.join().is_ok());
        assert!(!r.is_left());
        r.trace.tail(&["rescue", "exit"]);
        gate.request();
    }
}
/// Nobody can open the cooler any more, but the loop still has it.
#[test]
fn a_loop_that_is_well_says_the_last_word_when_nobody_else_can() {
    for is_alone in [true, false] {
        let mut r = Rig::with(HASTY);
        r.start();
        until(|| r.trace.has("target"));
        let gate = Stop::new();
        *lock(&r.rescue.hangs) = Some(gate.clone());
        // iCUE could have it by now, unless somebody has just looked.
        r.host.guard.saw_icue(Instant::now(), is_alone.then_some(false));
        r.host.guard.alarm();
        r.trace.tail(&["exit"]);
        assert_eq!((r.trace.has("onboard"), r.is_left()), (is_alone, !is_alone));
        gate.request();
    }
}
/// What somebody saw before a sleep, or a while ago, says nothing.
#[test]
fn only_a_fresh_look_at_the_processes_counts() {
    let r = Rig::new();
    r.guard();
    let guard = &r.host.guard;
    assert!(!guard.is_alone());
    r.host.poll();
    assert!(guard.is_alone());
    r.host.resume();
    assert!(!guard.is_alone());
    r.clients.running.store(true, SeqCst);
    r.host.poll();
    assert!(!guard.is_alone());
    guard.saw_icue(Instant::now(), Some(false));
    assert!(guard.is_alone());
    // Nobody can say.
    r.clients.unknown.store(true, SeqCst);
    r.host.poll();
    assert!(!guard.is_alone());
    guard.saw_icue(Instant::now(), Some(false));
    thread::sleep(ms(3100));
    assert!(!guard.is_alone());
}
/// Somebody talks to it all the time, and it may be a thread of noCUE that does not stop. If it was iCUE, it would only get the cooler back
/// in onboard mode. If not, nobody controls it.
#[test]
fn a_cooler_comes_first_if_nobody_can_say_whose_it_is() {
    let r = Rig::new();
    r.board.software.store(true, SeqCst);
    r.rescue.unsure.store(true, SeqCst);
    r.guard();
    let start = Instant::now();
    r.host.guard.alarm();
    assert!(start.elapsed() > Patience::default().short && start.elapsed() < ms(2400));
    assert!(!r.is_left());
    r.trace.tail(&["listen", "rescue", "rescue", "exit"]);
}
/// A cooler that was reset may be back by then.
#[test]
fn the_watchdog_tries_more_than_once() {
    let r = Rig::new();
    r.board.software.store(true, SeqCst);
    r.rescue.fails.store(true, SeqCst);
    r.guard();
    r.host.guard.loops[0].beat();
    let rescue = r.rescue.clone();
    let later = thread::spawn(move || {
        thread::sleep(ms(300));
        rescue.fails.store(false, SeqCst);
    });
    r.looks(URGENT);
    assert!(later.join().is_ok());
    assert!(!r.is_left() && r.trace.count("listen") > 1);
    r.trace.tail(&["listen", "rescue", "exit"]);
}
/// Nothing can hide between two looks: what is late when somebody looks was late, and a beat after that changes nothing.
#[test]
fn a_beat_that_comes_too_late_does_not_save_anybody() {
    let r = Rig::new();
    r.guard();
    let guard = &r.host.guard;
    guard.loops[0].beat();
    r.looks(URGENT - 1);
    guard.loops[0].beat();
    r.looks(URGENT - 1);
    assert!(!guard.is_ending());
    r.looks(1);
    assert!(guard.is_ending());
    guard.loops[0].park();
    guard.loops[0].beat();
    r.looks(1);
    guard.alarm();
    assert!(guard.is_ending());
    assert_eq!(r.trace.all(), ["listen", "rescue", "exit"]);
}
/// Hours can pass between two looks. The watchdog slept as well.
#[test]
fn time_spent_asleep_makes_nobody_late() {
    let mut r = Rig::new();
    r.start();
    until(|| r.trace.has("target"));
    r.clock.advance(3_600_000);
    r.looks(URGENT / 2);
    assert!(!r.host.guard.is_ending());
}

/// noCUE's loop hangs in the driver, and iCUE has the cooler. The process has to end, but iCUE must not lose its cooler for that.
#[test]
fn the_watchdog_leaves_a_cooler_alone_that_icue_was_just_heard_to_control() {
    for (heard, gone) in [(true, false), (false, false), (true, true)] {
        let mut r = Rig::new();
        let (gate, hold) = (Stop::new(), Arc::<AtomicBool>::default());
        let (wait, holds) = (gate.clone(), hold.clone());
        r.board.on(move |op, _| {
            if op == "read" && holds.load(SeqCst) {
                wait.wait(ms(9000));
            }
            Ok(())
        });
        r.start();
        until(|| r.trace.has("target"));
        hold.store(true, SeqCst);
        let reads = r.trace.count("read");
        until(|| r.trace.count("read") > reads);
        r.clients.running.store(true, SeqCst);
        r.rescue.heard.store(heard, SeqCst);
        r.host.poll();
        // Whatever the loop is stuck in could still take effect.
        assert!(r.owes());
        if gone {
            icue_is_gone(&r);
            r.rescue.fails.store(true, SeqCst);
            r.host.poll();
            r.rescue.fails.store(false, SeqCst);
        }
        let rescues = r.rescues();
        r.host.guard.alarm();
        assert!(r.trace.has("exit"));
        assert_eq!(r.is_left(), heard && !gone, "{heard} {gone}");
        assert_eq!(r.rescues() == rescues, heard && !gone);
        gate.request();
    }
}

#[test]
fn stale_handoff_cannot_rescue_over_icue_when_disposal_hangs() {
    let mut r = Rig::new();
    let gate = Stop::new();
    let blocker = gate.clone();
    r.board.on(move |op, _| {
        if op == "dispose" {
            blocker.wait(ms(6000));
        }
        Ok(())
    });
    r.start();
    until(|| r.trace.has("target"));
    r.clients.running.store(true, SeqCst);
    r.host.poll();
    until(|| r.trace.has("dispose"));
    assert!(!r.is_left());
    r.board.software.store(true, SeqCst);
    r.rescue.heard.store(true, SeqCst);
    r.looks(CALM);
    // The process ends because of the handle, but the cooler is iCUE's.
    assert!(r.trace.has("exit") && r.is_left());
    assert!(!r.trace.has("rescue"));
    gate.request();
}

macro_rules! panics {
    ($name:ident,$op:literal) => {
        #[test]
        fn $name() {
            let mut r = Rig::new();
            r.board.on(|name, _| {
                assert_ne!(name, $op, "fake driver panic");
                Ok(())
            });
            r.start();
            until(|| r.trace.has("exit"));
            r.trace.tail(&["rescue", "exit"]);
            assert!(!r.is_left());
        }
    };
}
panics!(panic_during_connect, "connect");
panics!(panic_entering_mode, "software");
panics!(panic_at_full_write, "full");
panics!(panic_read, "read");
panics!(panic_mode, "mode");
panics!(panic_during_control, "target");

#[test]
fn panic_in_controller_hands_back_and_ends_process() {
    let mut r = Rig::new();
    r.engine.panics.store(true, SeqCst);
    r.start();
    until(|| r.trace.has("exit"));
    r.trace.tail(&["rescue", "exit"]);
    assert!(!r.is_left());
}
#[test]
fn poisoned_snapshot_remains_readable_and_cannot_break_handoff() {
    let mut r = Rig::new();
    let _ = attempt(|| {
        let _held = lock(&r.hub.settings);
        panic!("simulated poisoned publisher");
    });
    r.start();
    until(|| r.trace.has("target"));
    assert!(r.host.halt(Reason::Stop));
    assert!(!r.is_left());
}
#[test]
fn blocked_opens_no_device_and_a_later_conflict_releases_once() {
    let mut r = Rig::new();
    r.clients.running.store(true, SeqCst);
    r.rescue.heard.store(true, SeqCst);
    r.start();
    assert_eq!(r.state().cooling, CoolingStatus::Blocked);
    assert!(r.has_alert("icue-running"));
    assert_eq!(r.trace.all(), ["listen"]);
    assert!(r.host.active().is_none());
    r.clients.running.store(false, SeqCst);
    r.host.poll();
    until(|| r.trace.has("target"));
    // It is there again, and has the cooler already. noCUE lets go without another word.
    r.clients.running.store(true, SeqCst);
    r.host.poll();
    until(|| r.trace.has("dispose"));
    assert!(r.is_left());
    assert!(r.host.halt(Reason::Stop) && r.is_left());
    assert!(!r.trace.has("onboard") && !r.trace.has("rescue"));
}

#[test]
fn suspend_and_resume_reopen_handles_and_reset_control() {
    let mut r = Rig::new();
    r.start();
    until(|| r.trace.has("target"));
    assert!(r.host.halt(Reason::Suspend));
    until(|| r.trace.has("dispose"));
    r.clock.advance(20_000);
    r.host.poll();
    assert_eq!(r.trace.count("rescue"), 1);
    assert!(r.host.active().is_none());
    r.host.resume();
    until(|| {
        r.host.poll();
        r.trace.count("target") == 2
    });
    assert_eq!(r.engine.resets.load(SeqCst), 2);
    assert_eq!(r.trace.count("full"), 2);
}

/// iCUE runs and controls the cooler.
fn blocked() -> Rig {
    let r = Rig::new();
    r.board.software.store(true, SeqCst);
    r.clients.running.store(true, SeqCst);
    r.rescue.heard.store(true, SeqCst);
    r.host.poll();
    assert!(r.hub.blocked.load(SeqCst));
    assert_eq!(r.trace.all(), ["listen"]);
    assert!(r.is_left() && !r.owes());
    lock(&r.trace.0).clear();
    r
}
fn icue_is_gone(r: &Rig) {
    r.clients.running.store(false, SeqCst);
    r.rescue.heard.store(false, SeqCst);
}

#[test]
fn manual_icue_exit_then_stop_or_suspend_between_polls() {
    for reason in [Reason::Stop, Reason::Suspend, Reason::ConsoleClose, Reason::Shutdown, Reason::Crash] {
        let r = blocked();
        icue_is_gone(&r);
        assert!(r.host.halt(reason));
        assert!(!r.is_left());
        assert_eq!(r.trace.all(), ["rescue"]);
    }
}

/// It ends and starts again before anybody looks, and the new one hangs.
#[test]
fn what_was_heard_a_while_ago_does_not_count_on_the_way_out() {
    for reason in [Reason::Stop, Reason::Suspend, Reason::Shutdown] {
        let r = blocked();
        r.rescue.heard.store(false, SeqCst);
        assert!(r.host.halt(reason));
        assert!(!r.is_left());
    }
}

/// It starts and is gone again before anybody looks.
#[test]
fn an_icue_that_comes_and_goes_between_two_polls_leaves_no_frozen_cooler() {
    for reason in [Reason::Stop, Reason::Suspend, Reason::Shutdown] {
        let r = blocked();
        icue_is_gone(&r);
        r.host.poll();
        assert!(!r.is_left() && !r.owes());
        r.board.software.store(true, SeqCst);
        assert!(r.host.halt(reason));
        assert!(!r.is_left());
    }
}

#[test]
fn close_icue_recovers_immediately_even_after_failed_service_stop() {
    for error in [false, true] {
        let mut r = blocked();
        r.ready();
        r.clients.service_error.store(error, SeqCst);
        assert_eq!(kept(&r.host, || r.host.close_icue()), !error);
        assert!(!r.hub.blocked.load(SeqCst));
        // noCUE takes over at once.
        until(|| r.trace.has("target"));
        assert!(r.host.halt(Reason::Stop));
        assert!(!r.is_left());
    }
}
#[test]
fn failed_release_after_closing_icue_must_not_be_forgotten_by_stop() {
    let r = blocked();
    r.rescue.fails.store(true, SeqCst);
    kept(&r.host, || r.host.close_icue());
    r.host.poll();
    assert!(r.owes() && r.has_alert("release-failed"));
    r.rescue.fails.store(false, SeqCst);
    assert!(r.host.halt(Reason::Suspend));
    assert!(!r.is_left());
}
/// It was not iCUE that was ended, so it still has the cooler.
#[test]
fn an_unverified_client_that_controls_the_cooler_keeps_it() {
    let r = blocked();
    r.clients.untrusted.store(true, SeqCst);
    assert!(!kept(&r.host, || r.host.close_icue()));
    r.host.poll();
    assert!(r.is_left() && !r.owes());
    assert!(r.host.halt(Reason::Stop));
    assert!(r.is_left());
    assert!(r.trace.all().iter().all(|s| s == "listen"));
}
#[test]
fn closing_the_icue_that_drove_the_cooler_frees_it_even_if_another_one_lives() {
    let r = blocked();
    r.clients.untrusted.store(true, SeqCst);
    r.rescue.heard.store(false, SeqCst);
    assert!(!kept(&r.host, || r.host.close_icue()));
    r.host.poll();
    assert!(!r.is_left() && !r.owes());
    assert!(!r.trace.has("rescue"), "somebody could still be there, so it was listened to first");
    assert_eq!(r.state().cooling, CoolingStatus::Blocked);
}
#[test]
fn slow_service_close_does_not_block_suspend_or_terminate_client_afterwards() {
    let r = blocked();
    let gate = Stop::new();
    *lock(&r.clients.stop_gate) = Some(gate.clone());
    let h = r.host.clone();
    let close = thread::spawn(move || h.close_icue());
    until(|| r.clients.trace.has("services"));
    let start = Instant::now();
    assert!(r.host.halt(Reason::Suspend));
    gate.request();
    assert!(close.join().is_ok_and(|ok| !ok));
    r.host.resume();
    assert!(start.elapsed() < SECOND);
    assert!(!r.clients.trace.has("close") && r.is_left());
    assert!(r.trace.all().iter().all(|s| s == "listen"));
}
/// The PC goes to sleep while iCUE is just being ended.
#[test]
fn a_sleep_waits_for_a_client_that_is_being_closed_and_then_frees_the_cooler() {
    for _ in 0..20 {
        let r = blocked();
        r.rescue.heard.store(false, SeqCst);
        let h = r.host.clone();
        let close = thread::spawn(move || h.close_icue());
        assert!(r.host.halt(Reason::Suspend));
        if r.clients.trace.has("close") {
            assert!(!r.is_left());
        }
        r.host.halt(Reason::Stop);
        assert!(close.join().is_ok());
    }
}
#[test]
fn a_client_disappearing_during_service_stop_is_released() {
    let r = blocked();
    let gate = Stop::new();
    *lock(&r.clients.stop_gate) = Some(gate.clone());
    let h = r.host.clone();
    let close = thread::spawn(move || h.close_icue());
    until(|| r.clients.trace.has("services"));
    icue_is_gone(&r);
    r.host.poll();
    assert!(!r.is_left());
    gate.request();
    assert!(kept(&r.host, || close.join()).is_ok_and(|ok| ok));
}

#[test]
fn a_late_connect_cannot_reenter_software_while_the_watchdog_rescues() {
    let mut r = Rig::new();
    let h = r.host.clone();
    r.guard();
    let gate = Stop::new();
    *lock(&r.rescue.hangs) = Some(gate.clone());
    let thread = thread::spawn(move || h.guard.alarm());
    until(|| r.trace.has("listen"));
    r.tick();
    assert!(!r.is_left());
    assert!(!r.trace.has("software"));
    gate.request();
    assert!(thread.join().is_ok());
    until(|| r.trace.has("exit"));
}

#[test]
fn simultaneous_suspend_and_stop_both_wait_for_the_cooler() {
    for _ in 0..10 {
        let mut r = Rig::new();
        r.start();
        until(|| r.trace.has("target"));
        let h = r.host.clone();
        let t = thread::spawn(move || h.halt(Reason::Suspend));
        assert!(r.host.halt(Reason::Stop));
        assert!(!r.is_left());
        assert!(t.join().is_ok_and(|ok| ok));
        assert_eq!(r.trace.count("onboard"), 1);
    }
}
/// Windows shuts down while somebody stops the service. Whoever comes second must not tell Windows that all is done.
#[test]
fn a_second_stop_returns_only_after_the_first_one_has_finished() {
    let mut r = Rig::new();
    r.start();
    until(|| r.trace.has("target"));
    *lock(&r.rescue.slow) = ms(400);
    let h = r.host.clone();
    let first = thread::spawn(move || h.halt(Reason::Stop));
    until(|| r.trace.has("rescue"));
    assert!(r.host.halt(Reason::Shutdown));
    assert!(!r.is_left() && r.host.done.is_requested());
    assert!(first.join().is_ok_and(|ok| ok));
}

/// iCUE starts, listening whether it has the cooler takes long, iCUE is gone again, and at that moment the PC goes to sleep.
#[test]
fn a_sleep_in_the_middle_of_a_slow_handoff_is_still_in_time() {
    let mut r = Rig::new();
    r.start();
    until(|| r.trace.has("target"));
    *lock(&r.rescue.slow) = ms(500);
    r.rescue.heard.store(true, SeqCst);
    r.clients.running.store(true, SeqCst);
    let h = r.host.clone();
    let poll = thread::spawn(move || h.poll());
    until(|| r.trace.has("listen"));
    icue_is_gone(&r);
    let start = Instant::now();
    assert!(r.host.halt(Reason::Suspend));
    assert!(start.elapsed() < ms(1900), "{:?}", start.elapsed());
    assert!(!r.is_left() && poll.join().is_ok());
}

#[test]
fn cancelling_an_in_flight_read_never_writes_a_fresh_target() {
    let mut r = Rig::new();
    r.board.on(|op, limit| {
        if op == "read" {
            until(|| limit.is_stopped());
        }
        Ok(())
    });
    r.start();
    until(|| r.trace.has("read"));
    assert!(r.host.halt(Reason::Suspend));
    assert!(!r.trace.has("target") && !r.is_left());
    until(|| r.trace.has("dispose"));
}

/// Its own attempt to get the cooler back takes longer than a sleep can wait for it. That is no reason to end the process.
#[test]
fn a_loop_that_is_waiting_for_a_rescue_leaves_at_once() {
    let mut r = Rig::new();
    r.board.ignore_release.store(true, SeqCst);
    r.board.on(|op, _| if op == "target" { Err(DeviceError::lost("gone")) } else { Ok(()) });
    *lock(&r.rescue.slow) = ms(400);
    r.start();
    until(|| r.trace.has("rescue"));
    let start = Instant::now();
    assert!(r.host.halt(Reason::Suspend));
    assert!(start.elapsed() < ms(1700));
    assert!(!r.is_left());
    r.looks(URGENT - 1);
    assert!(!r.trace.has("exit"));
}

#[test]
fn sleeping_while_blocked_rechecks_ownership_when_resumed() {
    let mut r = blocked();
    r.ready();
    assert!(r.host.halt(Reason::Suspend));
    icue_is_gone(&r);
    r.host.poll();
    assert!(r.host.active().is_none());
    // Although nobody controls it during the night, nobody leaves it frozen.
    assert!(!r.is_left());
    r.host.resume();
    r.host.poll();
    assert!(r.host.active().is_some());
}
#[test]
fn console_close_waits_for_the_in_flight_watchdog_rescue() {
    let mut r = Rig::new();
    r.guard();
    r.host.poll();
    r.tick();
    let gate = Stop::new();
    *lock(&r.rescue.hangs) = Some(gate.clone());
    let h = r.host.clone();
    let watchdog = thread::spawn(move || h.guard.alarm());
    until(|| r.rescues() == 2);
    let h = r.host.clone();
    let started = Stop::new();
    let here = started.clone();
    let close = thread::spawn(move || {
        here.request();
        h.halt(Reason::ConsoleClose)
    });
    assert!(started.wait(ms(1000)));
    thread::sleep(ms(30));
    assert!(!close.is_finished());
    assert!(r.is_left());
    gate.request();
    assert!(close.join().is_ok());
    assert!(watchdog.join().is_ok());
    until(|| r.trace.has("exit"));
    assert!(!r.is_left());
}
#[test]
fn nothing_that_was_remembered_about_processes_counts_after_a_night_or_on_the_way_out() {
    let r = blocked();
    assert!(r.host.halt(Reason::Suspend));
    r.clients.trace.tail(&["forget", "look"]);
    r.host.resume();
    r.host.poll();
    r.clients.trace.tail(&["forget", "look"]);
    // Somebody else changes the duties, and nobody knows who.
    r.host.poll();
    r.clients.trace.tail(&["look", "look"]);
    r.hub.is_suspicious.store(true, SeqCst);
    r.host.poll();
    r.clients.trace.tail(&["forget", "look"]);
}

#[test]
fn panic_while_setting_onboard_ends_the_process_with_a_safe_cooler() {
    let mut r = Rig::new();
    r.board.on(|op, _| {
        assert_ne!(op, "onboard");
        Ok(())
    });
    r.start();
    until(|| r.trace.has("target"));
    let is_safe = r.host.halt(Reason::Stop);
    assert!(!is_safe || !r.is_left());
    until(|| r.trace.has("exit"));
    assert!(!r.is_left());
    assert_eq!(r.trace.count("exit"), 1);
}
#[test]
fn panic_in_disposal_after_confirmation_does_not_rescue_over_the_new_owner() {
    let mut r = Rig::new();
    let gate = Stop::new();
    let blocker = gate.clone();
    r.board.on(move |op, _| {
        if op == "dispose" {
            blocker.wait(ms(6000));
            panic!("fake disposal");
        }
        Ok(())
    });
    r.start();
    until(|| r.trace.has("target"));
    r.clients.running.store(true, SeqCst);
    r.host.poll();
    assert!(!r.is_left() && !r.owes());
    r.board.software.store(true, SeqCst);
    gate.request();
    until(|| r.trace.has("exit"));
    assert!(r.is_left() && !r.trace.has("rescue"));
}

/// They come back, or another program that is gone by now has frozen them. Nobody else would notice.
#[test]
fn other_coolers_are_asked_every_ten_seconds_while_ours_is_controlled() {
    let mut r = Rig::new();
    r.start();
    until(|| r.trace.has("target"));
    r.host.poll();
    assert_eq!(r.trace.count("others"), 1);
    for _ in 0..9 {
        r.clock.advance(1000);
        r.host.poll();
    }
    assert_eq!(r.trace.count("others"), 1);
    r.clock.advance(1000);
    r.host.poll();
    assert_eq!(r.trace.count("others"), 2);
    // One of them does not answer.
    r.rescue.fails.store(true, SeqCst);
    r.clock.advance(10_000);
    for n in 3..6 {
        r.host.poll();
        assert_eq!(r.trace.count("others"), n);
        r.clock.advance(1000);
    }
    assert!(r.has_alert("other-cooler") && !r.has_alert("release-failed"));
    r.rescue.fails.store(false, SeqCst);
    r.host.poll();
    assert!(!r.has_alert("other-cooler"));
    assert!(r.is_left(), "ours is still controlled");
}

#[test]
fn a_doubt_is_only_settled_by_a_look_that_began_after_it() {
    let r = Rig::new();
    let gate = Stop::new();
    *lock(&r.rescue.hangs) = Some(gate.clone());
    let care = r.host.care.clone();
    let look = thread::spawn(move || care.look(Ask::All, || false));
    until(|| r.trace.has("rescue"));
    r.host.guard.debt.raise();
    *lock(&r.rescue.hangs) = None;
    gate.request();
    assert_eq!(look.join().unwrap(), Handback::Done { rescued: false });
    assert!(r.owes());
    assert_eq!(r.host.care.look(Ask::All, || false), Handback::Done { rescued: false });
    assert!(!r.owes());
    // Those that noCUE does not control say nothing about the one that it does.
    r.host.guard.takes();
    r.host.care.look(Ask::Others, || false);
    assert!(r.owes());
    r.host.guard.lets_go();
    r.settles();
}

#[test]
#[cfg(windows)]
fn what_the_service_needs_stays_in_memory() {
    assert!(crate::platform::stay_in_memory());
}

/// The PC goes down or to sleep in a few seconds, and an iCUE that hangs has left the cooler alone.
#[test]
fn there_is_no_time_to_listen_for_long_on_the_way_down() {
    for reason in [Reason::Suspend, Reason::Shutdown, Reason::ConsoleClose] {
        let r = blocked();
        r.rescue.heard.store(false, SeqCst);
        lock(&r.rescue.patience).clear();
        assert!(r.host.halt(reason));
        let asked = lock(&r.rescue.patience).clone();
        assert!(!asked.is_empty() && asked.iter().all(|patience| *patience <= Patience::default().short), "{reason:?} {asked:?}");
    }
}

/// Whoever comes after that gets to know at once, because there are others who can help.
#[test]
fn nobody_waits_for_a_thread_that_is_stuck() {
    let r = Rig::new();
    let gate = Stop::new();
    *lock(&r.rescue.hangs) = Some(gate.clone());
    assert_eq!(r.host.care.look(Ask::All, || false), Handback::Failed);
    let start = Instant::now();
    assert_eq!(r.host.care.look(Ask::All, || false), Handback::Failed);
    let elapsed = start.elapsed();
    gate.request();
    assert!(elapsed < ms(700), "{elapsed:?}");
}
