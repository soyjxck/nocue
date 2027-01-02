// SPDX-License-Identifier: GPL-3.0-or-later
use super::fake::*;
use nocue_core::{
    device::{DeviceMode, Fault, Handback, Which},
    limit::{Limit, Stop},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[test]
fn discards_preexisting_same_echo_and_ignores_unsolicited_or_other_commands() {
    let rig = Rig::new();
    let dev = rig.connect();
    let wire = rig.hid.first();
    let mut stale = vec![0; 65];
    stale[2] = 2;
    stale[4] = 1;
    wire.queue(stale.clone());
    let count = wire.discards.load(Ordering::SeqCst);
    wire.intercept(move |h, _, _| {
        let mut unsolicited = stale.clone();
        unsolicited[1] = 1;
        h.queue(unsolicited);
        let mut wrong = stale.clone();
        wrong[2] = 8;
        wrong[3] = 3;
        h.queue(wrong);
    });
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
    assert_eq!(wire.discards.load(Ordering::SeqCst), count + 1);
}

#[test]
fn a_lost_reply_has_one_retry_even_when_read_waits_until_its_deadline() {
    let rig = Rig::new();
    let dev = rig.connect();
    let wire = rig.hid.first();
    wire.clear();
    wire.wait_for_timeout.store(true, Ordering::Release);
    wire.intercept(|h, _, r| {
        if h.sent().len() == 1 {
            r.clear();
        }
    });
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
    assert_eq!(wire.commands(), [2, 2]);
    wire.clear();
    wire.intercept(|_, _, r| r.clear());
    assert_eq!(dev.mode(&limit()).unwrap_err().fault, Fault::Timeout);
    assert_eq!(wire.commands(), [2, 2]);
}

fn truncated(size: usize) {
    let rig = Rig::new();
    let dev = rig.connect();
    assert!(dev.read(&limit()).unwrap().coolant.is_some());
    rig.hid.first().intercept(move |h, q, r| {
        if q[2] == 8 {
            h.queue(r[..size].to_vec());
            r.clear();
        }
    });
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
}
cases!(truncated; empty(0), no_status(3), no_count(6), half_sensor(9), one_byte_short(64));

fn unconfirmed(reason: &'static str) {
    let rig = Rig::new();
    let dev = rig.connect();
    let wire = rig.hid.first();
    wire.clear();
    wire.intercept(move |h, q, r| {
        if q[2] == 6 {
            match reason {
                "timeout" => r.clear(),
                "rejected" => r[3] = 3,
                "short" => r.truncate(3),
                "unplugged" => h.unplugged.store(true, Ordering::Release),
                "wrong echo" => r[2] = 7,
                _ => unreachable!(),
            }
        }
    });
    let err = dev.set_duties(&duties(100, 93), &limit()).unwrap_err();
    assert_eq!(err.is_lost(), reason == "unplugged");
    assert_eq!(wire.writes.lock().unwrap().as_slice(), [0x18]);
    if reason == "unplugged" {
        assert_eq!(wire.commands().last(), Some(&6));
    }
}
cases!(unconfirmed;
    duty_timeout("timeout"), duty_rejected("rejected"), duty_short("short"), duty_unplugged("unplugged"), duty_wrong_echo("wrong echo"),
);

fn discovery_failure(name: &str, index: usize, value: u8) {
    let rig = Rig::new();
    rig.controller.edit(name, |p| p[index] = value);
    assert!(rig.open(&limit()).is_err());
    assert_eq!(rig.controller.mode(), 1);
    assert!(rig.hid.first().closed.load(Ordering::Acquire));
    assert!(rig.hid.first().commands().ends_with(&[1, 2, 2]));
}
cases!(discovery_failure;
    bad_port_count("connected.read",5,8), missing_pump("connected.read",6,0),
);

fn optional_discovery(name: &str, index: usize, value: u8) {
    let rig = Rig::new();
    rig.controller.edit(name, |p| p[index] = value);
    let dev = rig.connect();
    assert_eq!(dev.channels().len(), 7);
    assert_eq!(dev.read(&limit()).unwrap().coolant, Some(49.3));
    assert_eq!(dev.clone().lights().is_none(), name == "leds.read");
    assert_eq!(dev.identity().firmware.is_none(), name == "prop_13");
    assert_eq!(dev.identity().name == "Unknown AIO", matches!(name, "prop_57" | "prop_58"));
    assert_eq!(dev.set_duties(&duties(85, 70), &limit()).unwrap(), duties(85, 70));
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
}
cases!(optional_discovery;
    bad_led_count("leds.read",5,0), too_many_leds("leds.read",9,255),
    firmware_unavailable("prop_13",2,5), pump_unavailable("prop_57",2,5),
    radiator_unavailable("prop_58",2,5),
);

#[test]
fn a_failed_final_close_invalidates_only_the_affected_file() {
    let rig = Rig::new();
    let closes = AtomicUsize::new(0);
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |_, q, r| {
        if q[2] == 5 && q[5] == 0x20 && closes.fetch_add(1, Ordering::Relaxed) == 1 {
            r[3] = 3;
        }
    }));
    let dev = rig.connect();
    assert!(dev.clone().lights().is_none());
    assert_eq!(dev.read(&limit()).unwrap().coolant, Some(49.3));
    let closes = AtomicUsize::new(0);
    rig.hid.first().intercept(move |_, q, r| {
        if q[2] == 5 && q[5] == 0x18 && closes.fetch_add(1, Ordering::Relaxed) == 1 {
            r[3] = 3;
        }
    });
    assert_eq!(dev.set_duties(&duties(100, 93), &limit()).unwrap_err().fault, Fault::BadReply);
}

#[test]
fn rollback_when_mode_acknowledgement_lost() {
    let rig = Rig::new();
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(|_, q, r| {
        if q[2] == 1 && q[5] == 2 {
            r.clear();
        }
    }));
    assert!(rig.open(&limit()).is_err());
    assert_eq!(rig.controller.mode(), 1);
    assert!(rig.hid.first().closed.load(Ordering::Acquire));
}

#[test]
fn first_full_duty_failure_returns_onboard_before_identification() {
    let rig = Rig::new();
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(|_, q, r| {
        if q[2] == 6 {
            r[3] = 3;
        }
    }));
    assert!(rig.open(&limit()).is_err());
    assert_eq!(rig.controller.mode(), 1);
    assert_eq!(rig.hid.first().writes.lock().unwrap().as_slice(), [0x18]);
    assert!(!rig.hid.first().sent().iter().any(|q| q[2] == 2 && q[3] == 0x13));
}

#[test]
fn stop_during_setup_uses_independent_deadline_for_rollback() {
    let rig = Rig::new();
    let stop = Stop::new();
    let limit = Limit::new(Duration::from_secs(2), &stop);
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |_, q, _| {
        if q[2] == 13 {
            stop.request();
        }
    }));
    assert_eq!(rig.open(&limit).err().unwrap().fault, Fault::Stopped);
    assert_eq!(rig.controller.mode(), 1);
    assert!(rig.hid.first().closed.load(Ordering::Acquire));
}

#[test]
fn setup_returning_after_yield_leaves_mode_and_rescue_to_the_supervisor() {
    let rig = Rig::new();
    let stop = Stop::new();
    let pass = Limit::new(Duration::from_secs(2), &stop);
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |_, q, _| {
        if q[2] == 13 {
            // The driver has accepted this command but has not returned to noCUE yet.
            stop.yield_control();
        }
    }));
    assert_eq!(rig.open(&pass).err().unwrap().fault, Fault::Stopped);
    assert_eq!(rig.hid.first().sent().last().unwrap()[2], 13);
    assert_eq!(rig.controller.mode(), 2);
    assert!(rig.hid.first().closed.load(Ordering::Acquire));
    // Stopping the old loop must not clear the rescue obligation if the new owner goes away.
    assert_eq!(rig.hand_back(Which::All, Duration::from_millis(500)), Handback::Done { rescued: true });
    assert_eq!(rig.controller.mode(), 1);
}

#[test]
fn setup_panic_rolls_back_and_closes() {
    let rig = Rig::new();
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(|_, q, _| {
        if q[2] == 8 {
            panic!("simulated failure during discovery");
        }
    }));
    assert!(rig.open(&limit()).is_err());
    assert_eq!(rig.controller.mode(), 1);
    assert!(rig.hid.first().closed.load(Ordering::Acquire));
}

#[test]
fn a_cooler_that_was_lost_during_setup_is_not_forgotten() {
    let rig = Rig::new();
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(|h, q, _| {
        if q[2] == 8 {
            h.unplugged.store(true, Ordering::Release);
        }
    }));
    assert!(rig.open(&limit()).err().unwrap().is_lost());
    assert_eq!(rig.controller.mode(), 2);
    assert_eq!(rig.hand_back(Which::All, Duration::from_millis(500)), Handback::Done { rescued: true });
    assert_eq!(rig.controller.mode(), 1);
    let handles = rig.hid.opened();
    assert_eq!(handles.len(), 2);
    assert!(handles.iter().all(|h| h.closed.load(Ordering::Acquire)));
}

#[test]
fn both_mode_reads_must_agree() {
    let rig = Rig::new();
    let dev = rig.connect();
    let seen = AtomicUsize::new(0);
    let wire = rig.hid.first();
    wire.clear();
    wire.intercept(move |_, q, r| {
        if q[2] == 2 && seen.fetch_add(1, Ordering::AcqRel) == 1 {
            r[4] = 2;
        }
    });
    let error = dev.set_mode(DeviceMode::Onboard, &limit()).unwrap_err();
    assert_eq!(error.fault, Fault::BadReply);
    assert_eq!(wire.commands(), [1, 2, 2]);
}

#[test]
fn first_stale_mode_reply_cannot_confirm_a_failed_rescue() {
    let rig = Rig::new();
    rig.controller.mode.store(2, Ordering::Release);
    rig.controller.ignore_mode.store(true, Ordering::Release);
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(|h, q, r| {
        if q[2] == 2 {
            let mut stale = r.clone();
            stale[4] = 1;
            h.queue(stale);
        }
    }));
    assert_eq!(rig.hand_back(Which::All, Duration::from_millis(300)), Handback::Failed);
    assert_eq!(rig.controller.mode(), 2);
}

#[test]
fn queued_stale_temperature_cannot_mask_the_fresh_hot_reply() {
    let rig = Rig::new();
    rig.controller.temp(300);
    let dev = rig.connect();
    let mut foreign = vec![0];
    foreign.extend(rig.controller.payload("temps.read"));
    rig.controller.temp(560);
    rig.hid.first().intercept(move |h, q, r| {
        if q[2] == 8 && r[4] == 0x10 {
            h.queue(foreign.clone());
        }
    });
    assert_eq!(dev.read(&limit()).unwrap().coolant, Some(56.0));
}
