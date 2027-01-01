// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use nocue_core::{
    device::Fault,
    limit::{Limit, Stop},
};
use nocue_hid::SharedMutex;

use super::{fake::*, find};

#[test]
fn refuses_wrong_id_wrong_echo_doubled_short_or_silent_init_and_closes() {
    for fault in 0..6 {
        let rig = Rig::new(0x1c0d);
        rig.shared.intercept(move |fake, _, r| match fault {
            0 => r[0] = 1,
            1 => r[1] = 0,
            2 => r[2] = 0,
            3 => fake.queue(r.clone()),
            4 => r.truncate(64),
            _ => r.clear(),
        });
        let error = rig.open().err().unwrap();
        assert_eq!(error.fault, if fault == 5 { Fault::Timeout } else { Fault::BadReply });
        assert!(rig.shared.closed.load(Ordering::Acquire));
        assert_eq!(rig.shared.sent.lock().unwrap().len(), 1);
    }
}

#[test]
fn nobody_changes_pages_if_another_program_is_active() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    let mut foreign = vec![0; 65];
    foreign[1..4].copy_from_slice(&[2, 0, 1]);
    rig.shared.queue(foreign);
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
    assert_eq!(rig.shared.sent.lock().unwrap().len(), 1);
    assert!(dev.read(&limit()).is_ok());
}

#[test]
fn a_late_reply_to_the_same_register_cannot_be_the_next_sample() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    rig.shared.intercept(|_, cmd, r| {
        if cmd == [3, 0x88, 0] {
            r.clear();
        }
    });
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::Timeout);
    rig.shared.intercept(|_, _, _| ());
    let mut late = vec![0; 65];
    late[1..5].copy_from_slice(&[3, 0x88, 115, 0]);
    rig.shared.queue(late);
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
    assert_eq!(rig.shared.sent.lock().unwrap().len(), 2);
    assert_eq!(find(&dev.read(&limit()).unwrap(), "voltage.in"), Some(230.0));
}

#[test]
fn a_foreign_page_ack_or_duplicate_in_the_middle_aborts_the_sample() {
    for duplicate in [false, true] {
        let rig = Rig::new(0x1c0d);
        let dev = rig.open().unwrap();
        rig.shared.intercept(move |fake, cmd, r| {
            if cmd == [3, 0x8c, 0] {
                let mut extra = r.clone();
                if !duplicate {
                    extra[1..4].copy_from_slice(&[2, 0, 1]);
                }
                fake.queue(extra);
            }
        });
        assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
        assert!(rig.shared.sent.lock().unwrap().len() <= 11);
    }
}

#[test]
fn a_page_switch_with_no_echo_cannot_relabel_the_second_rail() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    rig.shared.intercept(|fake, cmd, _| {
        if cmd == [3, 0x8b, 0] && fake.page.load(Ordering::Acquire) == 1 {
            fake.page.store(2, Ordering::Release);
        }
    });
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
    assert_eq!(rig.shared.page.load(Ordering::Acquire), 2);
    assert_eq!(rig.shared.sent.lock().unwrap().last(), Some(&[3, 0x8b, 0]));
}

#[test]
fn a_switch_before_the_first_voltage_stops_before_even_reading_current() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    rig.shared.intercept(|fake, cmd, _| {
        if cmd == [2, 0, 1] {
            fake.page.store(0, Ordering::Release);
        }
    });
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
    let sent = rig.shared.sent.lock().unwrap();
    assert!(sent.ends_with(&[[2, 0, 1], [3, 0x8b, 0]]));
}

#[test]
fn an_unusable_voltage_omits_its_entire_rail_and_preserves_the_rest() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    rig.shared.intercept(|fake, cmd, r| {
        if cmd == [3, 0x8b, 0] && fake.page.load(Ordering::Acquire) == 1 {
            r[3..5].fill(0);
        }
    });
    let values = dev.read(&limit()).unwrap();
    assert!(!values.iter().any(|v| v.id.starts_with("5v.")));
    assert_eq!(find(&values, "3v3.current"), Some(0.5625));
    assert_eq!(find(&values, "12v.current"), Some(10.75));
}

#[test]
fn a_short_budget_is_reserved_for_the_primary_telemetry() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    let readings = dev.read(&Limit::time_only(Duration::from_millis(240))).unwrap();
    assert_eq!(find(&readings, "temperature.max"), Some(33.5));
    assert_eq!(find(&readings, "3v3.current"), Some(0.5625));
    assert_eq!(find(&readings, "fan.manual"), None);
    assert_eq!(find(&readings, "ocp.multi"), None);
    assert_eq!(rig.shared.sent.lock().unwrap().last(), Some(&[2, 0, 0]));
}

#[test]
fn a_changed_fan_mode_or_silent_register_leaves_the_main_readings_intact() {
    for fault in 0..4 {
        let rig = Rig::new(0x1c0d);
        let dev = rig.open().unwrap();
        let checked = AtomicBool::new(false);
        rig.shared.intercept(move |_, cmd, reply| match cmd {
            [3, 0xf0, 0] if fault == 0 => reply.clear(),
            [3, 0x3b, 0] if fault == 1 => reply.clear(),
            [3, 0xf0, 0] if checked.swap(true, Ordering::Relaxed) => {
                if fault == 2 {
                    reply[3] = 0;
                } else {
                    reply.clear();
                }
            }
            _ => {}
        });
        let readings = dev.read(&limit()).unwrap();
        assert_eq!(find(&readings, "fan.duty"), None);
        assert_eq!(find(&readings, "fan.manual"), None);
        assert_eq!(find(&readings, "fan.rpm"), Some(968.0));
        assert_eq!(find(&readings, "temperature.max"), Some(33.5));
    }
}

#[test]
fn a_wrong_or_extra_reply_during_a_fan_query_still_signals_a_conflict() {
    for duplicate in [false, true] {
        let rig = Rig::new(0x1c0d);
        let dev = rig.open().unwrap();
        rig.shared.intercept(move |fake, cmd, reply| {
            if cmd == [3, 0x3b, 0] {
                if duplicate {
                    fake.queue(reply.clone());
                } else {
                    reply[2] = 0x90;
                }
            }
        });
        assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
    }
}

#[test]
fn unplug_or_stop_after_every_command_ends_io_at_once() {
    for at in 2..=28 {
        for lost in [true, false] {
            let rig = Rig::new(0x1c0d);
            let dev = rig.open().unwrap();
            let stop = Stop::new();
            let deadline = Limit::new(Duration::from_secs(2), &stop);
            rig.shared.intercept(move |fake, _, _| {
                if fake.sent.lock().unwrap().len() == at {
                    if lost {
                        fake.lost.store(true, Ordering::Release);
                    } else {
                        stop.request();
                    }
                }
            });
            let error = dev.read(&deadline).unwrap_err();
            assert_eq!(error.fault, if lost { Fault::ConnectionLost } else { Fault::Stopped });
            assert_eq!(rig.shared.sent.lock().unwrap().len(), at);
            dev.close();
            assert!(dev.read(&limit()).unwrap_err().is_lost());
        }
    }
}

#[test]
fn expired_or_busy_guard_never_sends() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    let mutex = SharedMutex::new(&rig.name);
    let _held = mutex.acquire(Duration::from_secs(1), &limit(), &AtomicBool::new(false)).unwrap().unwrap();
    for time in [Duration::ZERO, Duration::from_millis(5)] {
        let dev = dev.clone();
        let error = thread::spawn(move || dev.read(&Limit::time_only(time)).unwrap_err()).join().unwrap();
        assert_eq!(error.fault, Fault::Timeout);
    }
    assert_eq!(rig.shared.sent.lock().unwrap().len(), 1);
}

#[test]
fn concurrent_reads_cannot_interleave_a_page_selection_and_its_readings() {
    let rig = Rig::new(0x1c0d);
    let dev = rig.open().unwrap();
    rig.shared.intercept(|_, _, _| thread::yield_now());
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let dev = Arc::clone(&dev);
            thread::spawn(move || {
                for _ in 0..5 {
                    let readings = dev.read(&limit()).unwrap();
                    assert_eq!(find(&readings, "5v.current"), Some(1.6875));
                    assert_eq!(find(&readings, "3v3.current"), Some(0.5625));
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
}
