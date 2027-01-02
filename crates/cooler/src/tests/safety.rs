// SPDX-License-Identifier: GPL-3.0-or-later
use super::fake::*;
use nocue_core::{
    device::{CoolerRescue, DeviceMode, Family, Fault, Handback, Which},
    limit::{Limit, Stop},
    option::Options,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const BUDGET: Duration = Duration::from_secs(2);

fn new_fans(status: u8) {
    let rig = Rig::new();
    let c = &rig.controller;
    c.edit("connected.read", |p| p[7..13].fill(0));
    c.edit("duty.read", |p| {
        for i in 1..=6 {
            p[8 + 4 * i] = 0;
        }
    });
    let dev = rig.connect();
    assert_eq!(dev.channels().len(), 1);
    c.temp(560);
    c.edit("connected.read", |p| p[7..13].fill(status));
    assert_eq!(dev.read(&limit()).unwrap().coolant, Some(56.0));
    let last = dev.read(&limit()).unwrap();
    assert_eq!(last.coolant, Some(56.0));
    let error = last.broken.unwrap();
    assert!(error.is_lost());
    assert!(error.message.contains("fan"));
    // The host still needs a working handoff on this handle before rediscovery.
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    dev.close();
    let again = rig.connect();
    assert_eq!(again.channels().len(), 7);
    assert!(again.read(&limit()).unwrap().channels.iter().all(|c| c.duty == Some(100)));
}
cases!(new_fans; spinning_fans_appear(7), stopped_fans_appear(2));

#[test]
fn only_the_same_new_port_on_consecutive_reads_triggers_rediscovery() {
    let rig = Rig::new();
    let c = &rig.controller;
    c.edit("connected.read", |p| p[7..9].fill(0));
    let dev = rig.connect();
    for pair in [[7, 0], [0, 7], [0, 0], [0, 7], [7, 0]] {
        c.edit("connected.read", |p| p[7..9].copy_from_slice(&pair));
        dev.read(&limit()).unwrap();
    }
    c.edit("connected.read", |p| p[5] = 6);
    dev.read(&limit()).unwrap();
    c.edit("connected.read", |p| p[5] = 7);
    dev.read(&limit()).unwrap();
    c.edit("connected.read", |p| p[7] = 2);
    assert!(dev.read(&limit()).unwrap().broken.unwrap().is_lost());
}

#[test]
fn disappearing_and_returning_known_fan_does_not_disconnect() {
    let rig = Rig::new();
    let dev = rig.connect();
    for status in [0, 0, 0, 7, 7] {
        rig.controller.edit("connected.read", |p| p[7] = status);
        let read = dev.read(&limit()).unwrap();
        assert_eq!(read.channels[1].rpm, (status == 7).then_some(1992));
    }
}

#[test]
fn failures_after_hot_reading_keep_critical_coolant_and_stopped_pump() {
    let rig = Rig::new();
    let dev = rig.connect();
    rig.controller.temp(560);
    rig.controller.edit("speeds.read", |p| p[6..8].fill(0));
    rig.hid.first().intercept(|_, q, r| {
        if q[2] == 8 && r[4] == 7 {
            r[3] = 3;
        }
    });
    for _ in 0..14 {
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(sample.coolant, Some(56.0));
        assert_eq!(sample.channels[0].rpm, Some(0));
        assert!(sample.channels.iter().all(|c| c.duty.is_none()));
    }
}

#[test]
fn a_missing_close_reply_does_not_erase_a_hot_measurement() {
    let rig = Rig::new();
    let dev = rig.connect();
    rig.controller.temp(560);
    let closes = AtomicUsize::new(0);
    rig.hid.first().intercept(move |_, q, r| {
        if q[2] == 5 && q[5] == 0x21 && closes.fetch_add(1, Ordering::Relaxed) > 0 {
            r.clear();
        }
    });
    let reading = dev.read(&limit()).unwrap();
    assert_eq!(reading.coolant, Some(56.0));
    assert_eq!(reading.channels[0].rpm, Some(2610));
}

/// It is there and answers, so nobody may take that for silence. But there is nothing to go by.
#[test]
fn well_formed_reports_without_a_usable_value_are_an_empty_reading() {
    let rig = Rig::new();
    let dev = rig.connect();
    rig.controller.edit("temps.read", |p| {
        p[6] = 1;
        p[9] = 1;
    });
    rig.controller.edit("speeds.read", |p| p[6..20].fill(255));
    rig.controller.edit("duty.read", |p| {
        for i in 0..7 {
            p[8 + 4 * i] = 101;
        }
    });
    let reading = dev.read(&limit()).unwrap();
    assert_eq!((reading.coolant, reading.probe, reading.broken.as_ref()), (None, None, None));
    assert!(reading.channels.len() == 7 && reading.channels.iter().all(|c| c.rpm.is_none() && c.duty.is_none()));
    // Reports that make no sense at all are another matter.
    rig.hid.first().intercept(|_, q, r| {
        if q[2] == 8 {
            r[4..6].fill(0xee);
        }
    });
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
}

#[test]
fn timeout_at_first_endpoint_keeps_later_readings() {
    let rig = Rig::new();
    let dev = rig.connect();
    rig.hid.first().intercept(|_, q, r| {
        if q[2] == 8 && r[4] == 0x10 {
            r.clear();
        }
    });
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(sample.coolant, None);
    assert_eq!(sample.probe, None);
    assert_eq!(sample.channels[0].rpm, Some(2610));
    assert_eq!(sample.channels[0].duty, Some(100));
}

/// The next call would only say that the connection is gone. That the coolant was at 59 degrees would be lost with it.
fn breaks_off(endpoint: u8, coolant: Option<f64>, rpm: Option<u16>) {
    let rig = Rig::new();
    let dev = rig.connect();
    rig.controller.temp(590);
    rig.hid.first().intercept(move |h, q, r| {
        if q[2] == 8 && r[4] == endpoint {
            h.unplugged.store(true, Ordering::Release);
        }
    });
    let Some(coolant) = coolant else {
        assert!(dev.read(&limit()).unwrap_err().is_lost());
        return;
    };
    let reading = dev.read(&limit()).unwrap();
    assert_eq!((reading.coolant, reading.channels[0].rpm), (Some(coolant), rpm));
    assert!(reading.channels.iter().all(|c| c.duty.is_none()));
    assert!(reading.broken.unwrap().is_lost());
    assert!(dev.read(&limit()).unwrap_err().is_lost());
}
cases!(breaks_off;
    before_anything_was_read(0x10, None, None), after_the_temperature(9, Some(59.0), None),
    after_the_ports(6, Some(59.0), None), after_the_speeds(7, Some(59.0), Some(2610)),
);

/// Whoever asked for the stop does not want to know, but the next run will: the coolant was too hot.
#[test]
fn a_stop_does_not_hide_what_was_measured_before() {
    let rig = Rig::new();
    let dev = rig.connect();
    let stop = Stop::new();
    let limit = Limit::new(BUDGET, &stop);
    rig.hid.first().intercept(move |_, q, r| {
        if q[2] == 8 && r[4] == 7 {
            stop.request();
        }
    });
    let reading = dev.read(&limit).unwrap();
    assert_eq!((reading.coolant, reading.broken.unwrap().fault), (Some(49.3), Fault::Stopped));
    assert_eq!(dev.read(&limit).unwrap_err().fault, Fault::Stopped);
}

#[test]
fn expired_and_stopped_calls_write_nothing() {
    let rig = Rig::new();
    let dev = rig.connect();
    let wire = rig.hid.first();
    wire.clear();
    let stop = Stop::new();
    stop.request();
    let expired = Limit::time_only(Duration::ZERO);
    let stopped = Limit::new(BUDGET, &stop);
    assert_eq!(dev.read(&expired).unwrap_err().fault, Fault::Timeout);
    assert_eq!(dev.set_mode(DeviceMode::Software, &stopped).unwrap_err().fault, Fault::Stopped);
    assert_eq!(dev.set_duties(&duties(100, 100), &expired).unwrap_err().fault, Fault::Timeout);
    assert!(wire.sent().is_empty());
}

const NOW: Handback = Handback::Done { rescued: true };
const ALREADY: Handback = Handback::Done { rescued: false };

fn second(rig: &Rig) -> Arc<Controller> {
    let second = Controller::new(0x0c32, "SECOND");
    rig.hid.controllers.lock().unwrap().push(second.clone());
    second
}

fn unplug(rig: &Rig, gone: &Controller) {
    rig.hid.controllers.lock().unwrap().retain(|c| c.info != gone.info);
    for handle in rig.hid.opened().iter().filter(|h| h.belongs_to(gone)) {
        handle.unplugged.store(true, Ordering::Release);
    }
}

/// Windows can get stuck while it looks for devices. By then the cooler that needs it is safe already.
#[test]
fn a_known_cooler_is_freed_before_anything_that_could_get_stuck() {
    let rig = Rig::new();
    let dev = rig.connect();
    let blocked = Stop::new();
    let resume = Stop::new();
    let (started, wake) = (blocked.clone(), resume.clone());
    rig.hid.first().intercept(move |_, q, _| {
        if q[2] == 8 {
            started.request();
            wake.wait(BUDGET);
        }
    });
    let read = thread::spawn(move || dev.read(&limit()));
    assert!(blocked.wait(BUDGET));
    let looks = Stop::new();
    let (looking, wake) = (looks.clone(), resume.clone());
    *rig.hid.on_enumerate.lock().unwrap() = Some(Arc::new(move || {
        looking.request();
        wake.wait(BUDGET);
    }));
    let connector = rig.connector.clone();
    let rescue = thread::spawn(move || connector.hand_back(Which::All, &limit()));
    assert!(looks.wait(BUDGET));
    assert_eq!(rig.controller.mode(), 1);
    assert!(!read.is_finished() && !rescue.is_finished());
    let handles = rig.hid.opened();
    assert_eq!(handles.len(), 2);
    assert_eq!(handles[1].commands(), [2, 1, 2, 2]);
    assert!(handles[1].closed.load(Ordering::Acquire) && !handles[0].closed.load(Ordering::Acquire));
    resume.request();
    assert_eq!(rescue.join().unwrap(), NOW);
    // The temperature reply was already captured before the fake stalled. The rescue switched to onboard mode in the meantime, so no
    // subsequent endpoint can return a new measurement.
    let partial = read.join().unwrap().unwrap();
    assert_eq!(partial.coolant, Some(49.3));
    assert!(partial.channels.iter().all(|c| c.rpm.is_none() && c.duty.is_none()));
}

#[test]
fn a_cooler_that_is_safe_already_gets_no_command() {
    let rig = Rig::new();
    let _dev = rig.connect();
    assert_eq!(rig.hand_back(Which::All, BUDGET), NOW);
    let opened = rig.hid.opened().len();
    for _ in 0..3 {
        assert_eq!(rig.hand_back(Which::All, BUDGET), ALREADY);
    }
    let later = &rig.hid.opened()[opened..];
    assert_eq!(later.len(), 3);
    assert!(later.iter().all(|h| h.commands() == [2, 2] && h.closed.load(Ordering::Acquire)));
}

/// It could have been switched to software mode again by a program that is gone by now. Nobody relies on what was true a moment ago.
#[test]
fn every_call_asks_again() {
    let rig = Rig::new();
    assert_eq!(rig.hand_back(Which::All, BUDGET), ALREADY);
    rig.controller.mode.store(2, Ordering::SeqCst);
    assert_eq!(rig.hand_back(Which::Others, BUDGET), NOW);
    assert_eq!(rig.controller.mode(), 1);
}

#[test]
fn setup_that_failed_does_not_hide_the_cooler() {
    let rig = Rig::new();
    rig.controller.edit("connected.read", |p| p[5] = 8);
    assert!(rig.open(&limit()).is_err());
    rig.controller.mode.store(2, Ordering::SeqCst);
    // Nobody controls it, so it counts among the others too.
    assert_eq!(rig.hand_back(Which::Others, BUDGET), NOW);
    assert_eq!(rig.controller.mode(), 1);
}

fn all(first_responds: bool) {
    let rig = Rig::new();
    rig.controller.mode.store(2, Ordering::SeqCst);
    rig.controller.ignore_mode.store(!first_responds, Ordering::SeqCst);
    let other = Controller::new(0x0c1c, "SECOND");
    other.mode.store(2, Ordering::SeqCst);
    rig.hid.controllers.lock().unwrap().push(other.clone());
    let expected = if first_responds { NOW } else { Handback::Failed };
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), expected);
    assert_eq!(other.mode(), 1);
    assert!(rig.hid.opened().iter().all(|h| h.closed.load(Ordering::Acquire)));
    rig.controller.ignore_mode.store(false, Ordering::SeqCst);
    let opened = rig.hid.opened().len();
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), if first_responds { ALREADY } else { NOW });
    // The one that had confirmed is only asked once more.
    assert!(rig.hid.opened()[opened..].iter().filter(|h| h.belongs_to(&other)).all(|h| h.commands() == [2, 2]));
}
cases!(all; both_answer(true), one_that_does_not_answer_keeps_nobody_waiting(false));

/// The confirmation of one says nothing about the other.
#[test]
fn nobody_answers_for_a_cooler_that_is_gone() {
    let rig = Rig::new();
    let dev = rig.connect();
    let second = second(&rig);
    second.mode.store(2, Ordering::SeqCst);
    unplug(&rig, &rig.controller);
    dev.close();
    assert_eq!(rig.hand_back(Which::All, Duration::from_millis(100)), Handback::Failed);
    assert_eq!((rig.controller.mode(), second.mode()), (2, 1));
    assert_eq!(rig.hand_back(Which::Others, Duration::from_millis(50)), Handback::Failed);
    // Each of them is asked for by its own name, and its neighbour does not come instead.
    let ids: Vec<_> = rig.connector.find().unwrap().into_iter().map(|found| found.id).collect();
    assert_eq!(ids, ["commander-core:SECOND"]);
    assert!(rig.connector.open("commander-core:ABC123", &Options::new(), &limit()).unwrap().is_none());
    rig.hid.controllers.lock().unwrap().push(rig.controller.clone());
    assert_eq!(rig.hand_back(Which::All, BUDGET), NOW);
    assert_eq!(rig.controller.mode(), 1);
    rig.connect();
    assert_eq!((rig.controller.mode(), second.mode()), (2, 1));
}

/// The loop of one cooler asks only for its own. The other one is somebody else's.
#[test]
fn one_cooler_is_handed_back_by_its_name() {
    let rig = Rig::new();
    let second = second(&rig);
    let one = |id: &str, time| rig.connector.hand_back_one(id, &Limit::time_only(time));
    assert_eq!(one("commander-core:ABC123", BUDGET), ALREADY);
    second.mode.store(2, Ordering::SeqCst);
    let dev = rig.connect();
    dev.close();
    assert_eq!((rig.controller.mode(), second.mode()), (2, 2));
    assert_eq!(one("commander-core:ABC123", BUDGET), NOW);
    assert_eq!((rig.controller.mode(), second.mode()), (1, 2));
    assert_eq!(one("commander-core:SECOND", BUDGET), NOW);
    assert_eq!(one("commander-core:NOBODY", BUDGET), Handback::NoCooler);
    // One that this process controls is left alone.
    let _dev = rig.connect();
    assert_eq!(one("commander-core:ABC123", BUDGET), ALREADY);
    assert_eq!(rig.controller.mode(), 2);
    // It is gone, and nobody knows how it was left. Safe ones may leave.
    second.mode.store(2, Ordering::SeqCst);
    let id = "commander-core:SECOND";
    let other = rig.connector.open(id, &Options::new(), &limit()).unwrap().unwrap();
    unplug(&rig, &second);
    other.close();
    assert_eq!(one(id, Duration::from_millis(100)), Handback::Failed);
    rig.hid.controllers.lock().unwrap().push(second.clone());
    assert_eq!(one(id, BUDGET), NOW);
    unplug(&rig, &second);
    assert_eq!(one(id, BUDGET), Handback::NoCooler);
}

#[test]
fn first_generation_core_requires_consent_and_uses_its_full_report_for_control_and_rescue() {
    let rig = Rig::pid(0x0c1c);
    let mut controller = Controller::new(0x0c1c, "ABC123");
    let info = &mut Arc::get_mut(&mut controller).unwrap().info;
    info.input_len = 1025;
    info.output_len = 1025;
    *rig.hid.controllers.lock().unwrap() = vec![controller.clone()];
    rig.connector.permit(Some(&Default::default()));
    assert_eq!(rig.open(&limit()).err().unwrap().fault, Fault::NotAllowed);
    assert!(rig.hid.opened().is_empty());
    rig.connector.permit(Some(&[("commander-core:ABC123".into(), true)].into()));
    let dev = rig.connect();
    assert_eq!(dev.read(&limit()).unwrap().coolant, Some(49.3));
    assert!(rig.hid.first().sent().iter().all(|p| p.len() == 1025));
    dev.close();
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), NOW);
    assert_eq!(controller.mode(), 1);

    let observer = rig.connector_for(rig.hid.clone());
    let icue = rig.other_program(&controller);
    let which = silent();
    assert_eq!(observer.hand_back(which, &limit()), Handback::Listening);
    icue.ask();
    assert_eq!(observer.hand_back(which, &limit()), Handback::Controlled);
    assert_eq!(controller.mode(), 2);
}

/// Nobody has ever tried noCUE with this model. Not a single byte goes to it until its owner has agreed.
#[test]
fn a_cooler_that_nobody_has_tried_is_left_alone_until_its_owner_agrees() {
    let rig = Rig::pid(0x0c1c);
    let id = "commander-core:ABC123";
    let permit = |allowed: bool| rig.connector.permit(Some(&[(id.to_owned(), allowed)].into()));
    let open = || rig.connector.open(id, &Options::new(), &limit());
    rig.connector.permit(Some(&Default::default()));
    rig.controller.mode.store(2, Ordering::SeqCst);
    let found = rig.connector.find().unwrap();
    assert!(found.len() == 1 && !found[0].is_tested);
    for which in [Which::All, Which::Others, silent(), Which::Unheard { since: Instant::now() }] {
        assert_eq!(rig.connector.hand_back(which, &limit()), ALREADY);
    }
    assert_eq!(rig.connector.hand_back_one(id, &limit()), ALREADY);
    assert_eq!(open().err().unwrap().fault, Fault::NotAllowed);
    assert!(rig.hid.opened().is_empty() && rig.controller.mode() == 2);
    unplug(&rig, &rig.controller);
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), ALREADY, "that is nobody's loss");
    rig.hid.controllers.lock().unwrap().push(rig.controller.clone());

    permit(true);
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), NOW);
    let dev = open().unwrap().unwrap();
    // The owner takes the permission back. What noCUE has taken still has to go back.
    permit(false);
    assert_eq!(rig.controller.mode(), 2);
    dev.close();
    assert_eq!(rig.connector.hand_back_one(id, &limit()), NOW);
    assert_eq!(rig.controller.mode(), 1);
    rig.controller.mode.store(2, Ordering::SeqCst);
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), ALREADY);
    assert_eq!(rig.controller.mode(), 2, "from here on it is somebody else's");

    // One that is known to work can be forbidden as well.
    let rig = Rig::new();
    rig.connector.permit(Some(&[(id.to_owned(), false)].into()));
    rig.controller.mode.store(2, Ordering::SeqCst);
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), ALREADY);
    assert!(rig.hid.opened().is_empty());
}

/// Several of them, some without a serial number. Each one has a name of its own, and is opened by it.
#[test]
fn every_cooler_can_be_told_apart_and_opened() {
    let rig = Rig::new();
    for path in ["fake-one", "fake-two"] {
        let mut nameless = Controller::at(path, 0x0c32, "X");
        Arc::get_mut(&mut nameless).unwrap().info.serial = None;
        rig.hid.controllers.lock().unwrap().push(nameless);
    }
    let ids = || rig.connector.find().unwrap().into_iter().map(|found| found.id).collect::<Vec<_>>();
    let coolers = rig.hid.controllers.lock().unwrap().clone();
    let numbers = coolers.iter().map(|cooler| cooler.info.serial.clone().unwrap_or_else(|| cooler.info.place()));
    let wanted: Vec<_> = numbers.map(|number| format!("commander-core:{number}")).collect();
    assert_eq!(ids(), wanted);
    // Whatever the order in which Windows finds them.
    rig.hid.controllers.lock().unwrap().reverse();
    let other_process = rig.connector_for(rig.hid.clone());
    let again: Vec<_> = other_process.find().unwrap().into_iter().map(|found| found.id).collect();
    assert!(again.iter().eq(wanted.iter().rev()), "{again:?}");
    for (id, cooler) in ids().iter().zip(&coolers) {
        let dev = rig.connector.open(id, &Options::new(), &limit()).unwrap().unwrap();
        assert_eq!(cooler.mode(), 2, "{id}");
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    }
    assert!(coolers.iter().all(|cooler| cooler.mode() == 1));
    assert!(rig.connector.open("commander-core:0C32", &Options::new(), &limit()).unwrap().is_none());
}

/// It is safe, so whoever took it out of the PC gets no warning about it for ever.
#[test]
fn a_safe_cooler_may_leave() {
    let rig = Rig::new();
    assert_eq!(rig.hand_back(Which::All, BUDGET), ALREADY);
    unplug(&rig, &rig.controller);
    assert_eq!(rig.hand_back(Which::All, BUDGET), ALREADY);
}

#[test]
fn a_cooler_is_known_by_its_serial_number_on_another_port() {
    let rig = Rig::new();
    let dev = rig.connect();
    unplug(&rig, &rig.controller);
    let moved = Controller::at("another port", 0x0c32, "ABC123");
    moved.mode.store(2, Ordering::SeqCst);
    rig.hid.controllers.lock().unwrap().push(moved.clone());
    assert_eq!(rig.hand_back(Which::All, BUDGET), NOW);
    assert_eq!(moved.mode(), 1);
    dev.close();
    rig.connect();
    assert_eq!(moved.mode(), 2);
}

#[test]
fn a_cooler_without_a_serial_number_is_known_by_its_port() {
    let rig = Rig::new();
    rig.hid.controllers.lock().unwrap().clear();
    let nameless = |port| {
        let mut one = Controller::at(port, 0x0c32, "");
        Arc::get_mut(&mut one).unwrap().info.serial = None;
        one.mode.store(2, Ordering::SeqCst);
        one
    };
    let (one, other) = (nameless("one"), nameless("other"));
    rig.hid.controllers.lock().unwrap().push(one.clone());
    let dev = rig.connect();
    dev.close();
    unplug(&rig, &one);
    rig.hid.controllers.lock().unwrap().push(other.clone());
    // It may be the same one. Nobody can tell, so nobody says that all is well.
    assert_eq!(rig.hand_back(Which::All, Duration::from_millis(50)), Handback::Failed);
    assert_eq!(other.mode(), 1);
}

#[test]
fn a_cooler_that_is_gone_for_a_moment_is_waited_for() {
    let rig = Rig::new();
    let _dev = rig.connect();
    // A USB reset.
    let gone = std::mem::take(&mut *rig.hid.controllers.lock().unwrap());
    let hid = rig.hid.clone();
    let back = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        *hid.controllers.lock().unwrap() = gone;
    });
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), Handback::Failed);
    assert_eq!(rig.hand_back(Which::All, BUDGET), NOW);
    assert_eq!(rig.controller.mode(), 1);
    back.join().unwrap();
}

#[test]
fn the_others_are_looked_after_without_disturbing_ours() {
    let rig = Rig::new();
    let second = second(&rig);
    for controller in [&rig.controller, &second] {
        controller.mode.store(2, Ordering::SeqCst);
    }
    let dev = rig.connect();
    assert_eq!((rig.controller.mode(), second.mode()), (2, 2));
    rig.hid.first().clear();
    second.ignore_mode.store(true, Ordering::SeqCst);
    assert_eq!(rig.connector.hand_back(Which::Others, &limit()), Handback::Failed);
    second.ignore_mode.store(false, Ordering::SeqCst);
    assert_eq!(rig.connector.hand_back(Which::Others, &limit()), NOW);
    assert_eq!(rig.connector.hand_back(Which::Others, &limit()), ALREADY);
    assert_eq!((rig.controller.mode(), second.mode()), (2, 1));
    assert!(rig.hid.opened()[1..].iter().all(|h| h.belongs_to(&second)));
    // One that arrives later.
    let third = Controller::new(0x0c32, "THIRD");
    third.mode.store(2, Ordering::SeqCst);
    rig.hid.controllers.lock().unwrap().push(third.clone());
    assert_eq!(rig.connector.hand_back(Which::Others, &limit()), NOW);
    assert_eq!((rig.controller.mode(), third.mode()), (2, 1));
    dev.close();
    assert_eq!(rig.connector.hand_back(Which::Others, &limit()), NOW);
    assert_eq!(rig.controller.mode(), 1);
}

/// Whoever sees software mode while this process is just taking over must not undo that.
#[test]
fn a_cooler_that_is_being_taken_over_is_not_handed_back() {
    let rig = Rig::new();
    let taken = Arc::new(std::sync::Mutex::new(None));
    let (connector, seat) = (rig.connector.clone(), taken.clone());
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |h, q, _| {
        // The first question about the mode is on its way, and at this moment somebody takes over.
        if q[2] == 2 && q[3] == 3 && h.sent().len() == 1 && seat.lock().unwrap().is_none() {
            *seat.lock().unwrap() = Some(connector.take_seat("fake-ABC123"));
            h.set_mode(2);
        }
    }));
    for _ in 0..2 {
        assert_eq!(rig.connector.hand_back(Which::Others, &limit()), ALREADY);
        assert_eq!(rig.controller.mode(), 2);
    }
    *rig.hid.filter.lock().unwrap() = None;
    drop(taken.lock().unwrap().take());
    assert_eq!(rig.connector.hand_back(Which::Others, &limit()), NOW);
}

fn silent() -> Which {
    Which::Silent { patience: Duration::from_millis(120), since: Instant::now() }
}

#[test]
fn a_cooler_that_somebody_controls_is_left_alone() {
    let rig = Rig::new();
    let icue = rig.other_program(&rig.controller);
    for _ in 0..3 {
        let which = silent();
        assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
        icue.ask();
        assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Controlled);
    }
    assert_eq!(rig.controller.mode(), 2);
    let ears = &rig.hid.opened()[1..];
    assert_eq!(ears.len(), 3);
    assert!(ears.iter().all(|h| h.sent().is_empty() && h.discards.load(Ordering::SeqCst) == 0 && h.closed.load(Ordering::Acquire)));
}

/// Its program still runs, but hangs. Or it was somebody with the same name all along.
#[test]
fn a_cooler_that_nobody_talks_to_is_freed() {
    let rig = Rig::new();
    let icue = rig.other_program(&rig.controller);
    icue.ask();
    let start = Instant::now();
    assert_eq!(rig.hand_back(silent(), BUDGET), NOW);
    assert!(start.elapsed() >= Duration::from_millis(120));
    assert_eq!(rig.controller.mode(), 1);
    // In its own mode it may be silent for as long as it likes.
    assert_eq!(rig.hand_back(silent(), BUDGET), ALREADY);
}

/// Whoever was heard a moment ago may have been ended since.
#[test]
fn what_was_heard_before_the_doubt_does_not_count() {
    let rig = Rig::new();
    let icue = rig.other_program(&rig.controller);
    let which = silent();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    icue.ask();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Controlled);
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Controlled);
    // Neither does what waits in a handle that was opened before.
    let which = silent();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    icue.ask();
    assert_eq!(rig.hand_back(silent(), BUDGET), NOW);
}

/// One is heard in every second call, the other one never. Both must be settled in the end.
#[test]
fn each_cooler_is_listened_to_for_itself() {
    let rig = Rig::new();
    let second = second(&rig);
    second.mode.store(2, Ordering::SeqCst);
    let icue = rig.other_program(&rig.controller);
    let which = silent();
    let start = Instant::now();
    while rig.connector.hand_back(which, &limit()) == Handback::Listening {
        assert!(start.elapsed() < BUDGET);
        thread::sleep(Duration::from_millis(10));
        icue.ask();
    }
    assert_eq!((rig.controller.mode(), second.mode()), (2, 1));
    assert!(rig.hid.opened().iter().skip(1).filter(|h| h.belongs_to(&rig.controller)).all(|h| h.sent().is_empty()));
}

/// What this process itself has asked must never pass for somebody who looks after the cooler.
#[test]
fn nobody_hears_himself() {
    let rig = Rig::new();
    let which = silent();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    let dev = rig.connect();
    for _ in 0..3 {
        // Whoever listens at the same time as somebody here still controls it cannot tell who that was.
        assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
        dev.read(&limit()).unwrap();
    }
    dev.close();
    let which = silent();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), NOW);
    rig.controller.mode.store(2, Ordering::SeqCst);
    let which = silent();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    assert_eq!(rig.hand_back(which, BUDGET), NOW);
}

/// Two replies can be a single question of somebody who only takes a look. But as long as he talks, it is not nobody's either.
#[test]
fn it_takes_more_than_a_word_or_two_to_own_a_cooler() {
    let rig = Rig::new();
    rig.controller.mode.store(2, Ordering::SeqCst);
    let tool = rig.other_program(&rig.controller);
    let which = silent();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    thread::sleep(Duration::from_millis(130));
    tool.say(&[0x0d, 1, 0x21]);
    tool.say(&[8, 1]);
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    assert_eq!(rig.connector.hand_back(which, &limit()), NOW);
}

/// It has confirmed onboard mode, and then this process has taken it again. Nobody else was ever there.
#[test]
fn what_this_process_does_is_not_taken_for_somebody_else() {
    let rig = Rig::new();
    let since = Instant::now();
    assert!(matches!(rig.connector.hand_back(Which::All, &limit()), Handback::Done { .. }));
    let dev = rig.connect();
    assert_eq!(rig.connector.hand_back(Which::Unheard { since }, &limit()), NOW);
    dev.close();
    let _dev = rig.connect();
    assert_eq!(rig.connector.hand_back(Which::Silent { patience: Duration::from_millis(120), since }, &limit()), Handback::Listening);
    // Somebody who was heard keeps it, whatever becomes of the others.
    let rig = Rig::new();
    let icue = rig.other_program(&rig.controller);
    let which = silent();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    icue.ask();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Controlled);
    assert_eq!(rig.connector.hand_back(Which::Unheard { since }, &limit()), Handback::Controlled);
    assert_eq!(rig.connector.hand_back(Which::Unheard { since: Instant::now() }, &limit()), NOW);
}

/// The thread that controls it is stuck in Windows and says nothing. So whoever is heard is somebody else.
#[test]
fn somebody_else_is_heard_even_if_this_process_has_not_let_go() {
    let rig = Rig::new();
    let dev = rig.connect();
    let which = silent();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    let icue = rig.other_program(&rig.controller);
    icue.ask();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Controlled);
    // It comes back and talks as well. Then nobody can tell.
    let which = silent();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    dev.mode(&limit()).unwrap();
    icue.ask();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
}

/// From the last command on it is nobody's, even if the handle stays open for as long as Windows likes.
#[test]
fn whoever_has_handed_it_back_does_not_control_it_any_more() {
    let rig = Rig::new();
    let dev = rig.connect();
    assert_eq!(rig.hand_back(Which::Others, BUDGET), ALREADY);
    rig.controller.ignore_mode.store(true, Ordering::SeqCst);
    assert!(dev.set_mode(DeviceMode::Onboard, &limit()).is_err());
    rig.controller.ignore_mode.store(false, Ordering::SeqCst);
    assert_eq!(rig.hand_back(Which::Others, BUDGET), NOW);
    // Until it takes it back.
    dev.set_mode(DeviceMode::Software, &limit()).unwrap();
    assert_eq!(rig.hand_back(Which::Others, BUDGET), ALREADY);
    assert_eq!(rig.controller.mode(), 2);
    dev.close();
    assert_eq!(rig.hand_back(Which::Others, BUDGET), NOW);
}

/// Nobody has heard who had it in the meantime.
#[test]
fn a_safe_cooler_that_is_gone_is_missed_after_somebody_else_was_there() {
    let rig = Rig::new();
    assert_eq!(rig.hand_back(Which::All, BUDGET), ALREADY);
    unplug(&rig, &rig.controller);
    assert_eq!(rig.hand_back(Which::All, BUDGET), ALREADY);
    rig.connector.distrust();
    assert_eq!(rig.hand_back(Which::All, Duration::from_millis(50)), Handback::Failed);
    rig.hid.controllers.lock().unwrap().push(rig.controller.clone());
    // After a failure it is told before it is asked.
    assert_eq!(rig.hand_back(Which::All, BUDGET), NOW);
    assert_eq!(rig.hand_back(Which::All, BUDGET), ALREADY);
}

/// Somebody controlled it when it went away, so it will be frozen when it comes back.
#[test]
fn a_cooler_that_was_lost_under_somebody_elses_control_is_missed() {
    let rig = Rig::new();
    assert_eq!(rig.hand_back(Which::All, BUDGET), ALREADY);
    let icue = rig.other_program(&rig.controller);
    let which = silent();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
    icue.ask();
    assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Controlled);
    unplug(&rig, &rig.controller);
    assert_eq!(rig.hand_back(Which::All, Duration::from_millis(50)), Handback::Failed);
}

#[test]
fn a_pc_without_a_cooler_is_not_a_failure() {
    let rig = Rig::new();
    let cooler = std::mem::take(&mut *rig.hid.controllers.lock().unwrap());
    for which in [Which::All, Which::Others, silent()] {
        assert_eq!(rig.connector.hand_back(which, &limit()), Handback::NoCooler);
    }
    cooler[0].mode.store(2, Ordering::SeqCst);
    *rig.hid.controllers.lock().unwrap() = cooler;
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), NOW);
}

/// One that cannot be opened could be in any mode.
#[test]
fn a_cooler_that_cannot_be_opened_is_not_safe() {
    let rig = Rig::new();
    let closed = nocue_core::hid::HidInfo {
        input_len: 0,
        usage_page: 0,
        usage: 0,
        path: "closed".into(),
        serial: None,
        ..rig.controller.info.clone()
    };
    rig.hid.extras.lock().unwrap().push(closed);
    for which in [Which::All, Which::Others, silent()] {
        assert_eq!(rig.hand_back(which, Duration::from_millis(150)), Handback::Failed);
    }
}

#[test]
fn handing_back_never_panics_and_keeps_to_its_time() {
    let rig = Rig::new();
    rig.controller.mode.store(2, Ordering::SeqCst);
    assert_eq!(rig.connector.hand_back(Which::All, &Limit::time_only(Duration::ZERO)), Handback::Failed);
    let start = Instant::now();
    rig.hid.filter.lock().unwrap().replace(Arc::new(|_, _, r| r.clear()));
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), Handback::Failed);
    assert!(start.elapsed() < Duration::from_secs(2));
    *rig.hid.on_enumerate.lock().unwrap() = Some(Arc::new(|| panic!("enumeration failed")));
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), Handback::Failed);
}

/// A cooler that hears everything, while nobody has the time for a question and an answer first.
#[test]
fn a_cooler_that_did_not_go_back_is_told_before_it_is_asked() {
    let rig = Rig::new();
    rig.controller.mode.store(2, Ordering::SeqCst);
    rig.controller.ignore_mode.store(true, Ordering::SeqCst);
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), Handback::Failed);
    rig.controller.ignore_mode.store(false, Ordering::SeqCst);
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), NOW);
    assert_eq!(rig.connector.hand_back(Which::All, &limit()), ALREADY);
    let began_with: Vec<_> = rig.hid.opened().iter().map(|h| h.sent()[0][2..6].to_vec()).collect();
    assert_eq!(began_with, [[2, 3, 0, 0], [1, 3, 0, 1], [2, 3, 0, 0]]);
}

/// The initial status check can time out without using up the time for the switch and both confirmations.
#[test]
fn a_slow_status_check_still_leaves_time_for_handback() {
    let rig = Rig::new();
    rig.controller.mode.store(2, Ordering::SeqCst);
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(|h, _, _| {
        if h.sent().len() == 1 {
            thread::sleep(Duration::from_millis(130));
        }
    }));
    assert_eq!(rig.connector.hand_back(Which::All, &Limit::time_only(BUDGET)), NOW);
    assert_eq!(rig.hid.opened().len(), 1, "in one go");
    assert_eq!(rig.hid.first().commands(), [2, 1, 2, 2]);
    assert_eq!(rig.controller.mode(), 1);
}

/// Even a single cooler shares the mutex with other Corsair devices that wait up to 300 ms.
#[test]
fn an_unconfirmed_handback_yields_the_mutex_and_can_be_retried() {
    let rig = Rig::new();
    rig.controller.mode.store(2, Ordering::SeqCst);
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(|h, _, reply| {
        h.wait_for_timeout.store(true, Ordering::Release);
        reply.clear();
    }));
    let start = Instant::now();
    assert_eq!(rig.connector.hand_back(Which::All, &Limit::time_only(BUDGET)), Handback::Failed);
    assert!(start.elapsed() < Duration::from_millis(300));
    assert_eq!(rig.controller.mode(), 1);
    *rig.hid.filter.lock().unwrap() = None;
    assert_eq!(rig.connector.hand_back(Which::All, &Limit::time_only(BUDGET)), NOW);
    assert_eq!(rig.hid.opened()[1].commands(), [1, 2, 2]);
}

/// What somebody thinks who gets an answer every time he asks.
fn after_listening(rig: &Rig, which: Which) -> (Handback, Duration) {
    let start = Instant::now();
    loop {
        let result = rig.connector.hand_back(which, &limit());
        if result != Handback::Listening {
            return (result, start.elapsed());
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// iCUE hangs, and the command to go back gets lost.
#[test]
fn nobody_listens_for_as_long_again_after_a_failed_attempt() {
    let patience = Duration::from_millis(2400);
    for comes_back in [false, true] {
        let rig = Rig::new();
        rig.controller.mode.store(2, Ordering::SeqCst);
        rig.controller.ignore_mode.store(true, Ordering::SeqCst);
        let which = Which::Silent { patience, since: Instant::now() };
        let (result, time) = after_listening(&rig, which);
        assert!(result == Handback::Failed && time >= patience);
        rig.controller.ignore_mode.store(false, Ordering::SeqCst);
        if comes_back {
            // From now on iCUE talks to it again. Then it does not lose it.
            let icue = rig.other_program(&rig.controller);
            assert_eq!(rig.connector.hand_back(which, &limit()), Handback::Listening);
            icue.ask();
            let before = rig.hid.opened().iter().filter(|h| !h.is_foreign()).map(|h| h.sent().len()).sum::<usize>();
            assert_eq!(after_listening(&rig, which).0, Handback::Controlled);
            assert_eq!(rig.hid.opened().iter().filter(|h| !h.is_foreign()).map(|h| h.sent().len()).sum::<usize>(), before);
        } else {
            let (result, time) = after_listening(&rig, which);
            assert!(result == NOW && time < patience - Duration::from_millis(600), "{time:?}");
            assert!(time >= Duration::from_millis(1400), "but nobody goes ahead without listening at all: {time:?}");
        }
    }
}

/// Whoever begins with the first one does not come back from the driver.
#[test]
fn a_neighbour_that_gets_somebody_stuck_does_not_keep_the_next_one_from_the_rest() {
    let rig = Rig::new();
    let second = Controller::new(0x0c32, "SECOND");
    rig.hid.controllers.lock().unwrap().push(second.clone());
    assert_eq!(rig.hand_back(Which::All, BUDGET), ALREADY);
    rig.connector.distrust();
    for cooler in [&rig.controller, &second] {
        cooler.mode.store(2, Ordering::SeqCst);
    }
    let gate = Stop::new();
    let (hold, first) = (gate.clone(), rig.controller.clone());
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |handle, _, _| {
        if handle.belongs_to(&first) {
            hold.wait(Duration::from_secs(4));
        }
    }));
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| rig.connector.hand_back(Which::All, &limit()));
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_millis(100));
        let mode = second.mode();
        gate.request();
        assert_eq!(mode, 1);
    });
}

/// It has said how warm it is. Then the cable is out, before anybody could look whether there is a second answer.
#[test]
fn a_temperature_that_has_arrived_is_not_lost() {
    let rig = Rig::new();
    let dev = rig.connect();
    rig.controller.temp(590);
    rig.hid.first().intercept(|h, q, r| {
        if q[2] == 8 && r[4] == 0x10 {
            h.is_last.store(true, Ordering::SeqCst);
        }
    });
    let reading = dev.read(&limit()).unwrap();
    assert_eq!(reading.coolant, Some(59.));
    assert!(reading.broken.is_some());
}

/// Windows takes its time to close a handle. Whoever has let go of a cooler does not control it any more, so others have to look after it.
#[test]
fn a_handle_that_does_not_close_keeps_nobody_away() {
    let rig = Rig::new();
    let gate = Stop::new();
    let hold = gate.clone();
    *rig.hid.on_close.lock().unwrap() = Some(Arc::new(move || _ = hold.wait(Duration::from_secs(4))));
    let dev = rig.connect();
    *rig.hid.on_close.lock().unwrap() = None;
    std::thread::scope(|scope| {
        scope.spawn(|| dev.close());
        std::thread::sleep(Duration::from_millis(50));
        let result = rig.connector.hand_back(Which::Others, &limit());
        let mode = rig.controller.mode();
        gate.request();
        assert_eq!((result, mode), (NOW, 1));
    });
}
