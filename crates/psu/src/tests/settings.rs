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
    device::{Family, Fault, MeterDevice},
    limit::{Limit, Stop},
    option::{DeviceOption, OptionKind, OptionValue, Options},
    state::DeviceKind,
};

use super::{fake::*, find};

const FAN: &str = "psu.fanAction";
const RAILS: &str = "psu.readRails";
const MODE: [u8; 3] = [3, 0xf0, 0];
const DUTY: [u8; 3] = [3, 0x3b, 0];
const FULL: [u8; 3] = [2, 0x3b, 100];
const AUTO: [u8; 3] = [2, 0xf0, 0];

fn fan(dev: &dyn MeterDevice) -> Option<DeviceOption> {
    dev.options().into_iter().find(|option| option.id == FAN)
}

fn action(dev: &dyn MeterDevice, prefix: &str) -> OptionValue {
    let option = fan(dev).unwrap();
    assert_eq!(option.value, option.usual);
    assert_eq!(option.value, OptionValue::Choice("keep".into()));
    assert!(option.kind.fits(&option.usual));
    assert!(!option.reopens);
    let OptionKind::Choice(choices) = option.kind else { panic!() };
    OptionValue::Choice(choices.into_iter().find(|c| c.id.starts_with(prefix)).unwrap().id)
}

fn manual() -> (Rig, Arc<dyn MeterDevice>) {
    let rig = Rig::new(0x1c0d);
    *rig.shared.fan.lock().unwrap() = Some(Fan { manual: true, duty: 45 });
    let dev = rig.open().unwrap();
    assert!(fan(&*dev).is_none());
    let values = dev.read(&limit()).unwrap();
    assert_eq!(find(&values, "fan.duty"), Some(45.0));
    rig.shared.sent.lock().unwrap().clear();
    (rig, dev)
}

#[test]
fn saved_and_live_rail_switch_only_changes_the_next_poll() {
    let rig = Rig::new(0x1c0d);
    let options = Options::from([(RAILS.into(), OptionValue::Switch(false))]);
    let dev = rig.family.open("psu-hid:abc", &options, &limit()).unwrap().unwrap();
    assert_eq!(dev.kind(), Some(DeviceKind::PowerSupply));
    let rail = || dev.options().into_iter().find(|o| o.id == RAILS).unwrap();
    assert_eq!(rail().usual, OptionValue::Switch(true));
    assert_eq!(rail().value, OptionValue::Switch(false));
    assert!(!rail().is_kept && !rail().reopens);
    let values = dev.read(&limit()).unwrap();
    assert_eq!(find(&values, "12v.current"), None);
    assert_eq!(find(&values, "power.out"), Some(140.0));
    assert_eq!(find(&values, "temperature.max"), Some(33.5));
    assert_eq!(find(&values, "fan.rpm"), Some(968.0));
    assert_eq!(find(&values, "ocp.multi"), Some(1.0));
    assert!(rig.shared.sent.lock().unwrap().iter().all(|cmd| cmd[0] != 2));
    rig.shared.sent.lock().unwrap().clear();
    assert_eq!(dev.set_option(RAILS, &OptionValue::Number(1), &limit()).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(dev.set_option(RAILS, &rail().usual, &Limit::time_only(Duration::ZERO)).unwrap_err().fault, Fault::Timeout);
    assert_eq!(rail().value, OptionValue::Switch(false));
    dev.set_option(RAILS, &rail().usual, &limit()).unwrap();
    assert_eq!(rail().value, OptionValue::Switch(true));
    assert!(rig.shared.sent.lock().unwrap().is_empty());
    assert_eq!(find(&dev.read(&limit()).unwrap(), "12v.current"), Some(10.75));
    dev.close();
    assert!(dev.set_option(RAILS, &OptionValue::Switch(false), &limit()).unwrap_err().is_lost());
}

#[test]
fn fan_actions_need_a_supported_product_and_matching_handshake() {
    for (pid, name, supported) in [
        (0x1c03, "HX550i", false),
        (0x1c04, "HX650i", false),
        (0x1c05, "HX750i", true),
        (0x1c06, "HX850i", true),
        (0x1c07, "HX1000i", true),
        (0x1c08, "HX1200i", true),
        (0x1c09, "RM550i", false),
        (0x1c0a, "RM650i", true),
        (0x1c0b, "RM750i", true),
        (0x1c0c, "RM850i", true),
        (0x1c0d, "RM1000i", true),
        (0x1c1e, "CORSAIR HX1000i PSU", true),
        (0x1c1f, "CORSAIR HX1500i Power Supply", true),
        (0x1c23, "HX1200i", true),
        (0x1c27, "HX1200i", true),
        (0x1c0d, "HX1000i", false),
        (0x1c0d, "", false),
        (0x1c0d, "RM1000i\0HX1200i", false),
        (0x1c0d, "RM1000iX", false),
    ] {
        let rig = Rig::new(pid);
        rig.shared.intercept(move |_, cmd, reply| {
            if cmd == [0xfe, 3, 0] {
                reply[3..].fill(0);
                reply[3..3 + name.len()].copy_from_slice(name.as_bytes());
            }
        });
        let dev = rig.open().unwrap();
        assert_eq!(find(&dev.read(&limit()).unwrap(), "fan.duty"), Some(27.0));
        assert_eq!(fan(&*dev).is_some(), supported, "{pid:x} {name}");
    }
}

#[test]
fn indistinguishable_supplies_never_offer_actions() {
    for serial in [None, Some("abc".to_owned())] {
        let rig = Rig::new(0x1c0d);
        let mut infos = rig.hid.infos.lock().unwrap();
        infos[0].serial = serial;
        let mut other = infos[0].clone();
        other.path = "another".into();
        infos.push(other);
        drop(infos);
        let found = rig.family.find().unwrap();
        assert_eq!(found.len(), 1);
        let dev = rig.family.open(&found[0].id, &Options::new(), &limit()).unwrap().unwrap();
        assert_eq!(find(&dev.read(&limit()).unwrap(), "fan.duty"), Some(27.0));
        assert!(fan(&*dev).is_none());
    }
}

#[test]
fn a_single_supply_without_a_serial_needs_a_product_match_and_no_malformed_id() {
    for (serial, eligible) in [(None, true), (Some("abc/def".to_owned()), false)] {
        let rig = Rig::new(0x1c0d);
        rig.hid.infos.lock().unwrap()[0].serial = serial;
        let dev = rig.family.open("psu-hid:1C0D", &Options::new(), &limit()).unwrap().unwrap();
        assert_eq!(find(&dev.read(&limit()).unwrap(), "fan.manual"), Some(1.0));
        assert_eq!(fan(&*dev).is_some(), eligible);
    }
}

#[test]
fn equivalent_linear11_modes_remain_visible_but_never_authorize_an_action() {
    let (rig, dev) = manual();
    for (word, expected) in [(0xf800_u16, 0.0), (0xf802, 1.0)] {
        rig.shared.intercept(move |_, cmd, reply| {
            if cmd == MODE {
                reply[3..5].copy_from_slice(&word.to_le_bytes());
            }
        });
        let values = dev.read(&limit()).unwrap();
        assert_eq!(find(&values, "fan.manual"), Some(expected));
        assert_eq!(find(&values, "fan.duty"), (expected == 1.0).then_some(45.0));
        assert!(fan(&*dev).is_none());
    }
}

#[test]
fn new_connection_restore_reset_and_forged_choices_never_command_a_fan() {
    let (_old, previous) = manual();
    let saved = action(&*previous, "full.");
    let rig = Rig::new(0x1c0d);
    let options = Options::from([(FAN.into(), saved.clone()), (RAILS.into(), OptionValue::Number(0))]);
    let dev = rig.family.open("psu-hid:abc", &options, &limit()).unwrap().unwrap();
    assert_eq!(*rig.shared.sent.lock().unwrap(), [[0xfe, 3, 0]]);
    assert_eq!(find(&dev.read(&limit()).unwrap(), "12v.power"), Some(124.0));
    let offer = fan(&*dev).unwrap();
    assert!(!offer.kind.fits(&saved));
    rig.shared.sent.lock().unwrap().clear();
    dev.set_option(FAN, &offer.usual, &limit()).unwrap();
    for value in [saved, OptionValue::Number(100), OptionValue::Switch(true), OptionValue::Choice("full".into())] {
        assert_eq!(dev.set_option(FAN, &value, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
    for id in ["fan.manual", "fan.duty", "ocp.multi", "12v.voltage"] {
        assert_eq!(dev.set_option(id, &action(&*dev, "auto."), &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
    assert!(rig.shared.sent.lock().unwrap().is_empty());
}

#[test]
fn one_write_per_live_action_with_readback_and_explicit_firmware_recovery() {
    let (rig, dev) = manual();
    let full = action(&*dev, "full.");
    let old_auto = action(&*dev, "auto.");
    dev.read(&limit()).unwrap();
    assert_eq!(action(&*dev, "full."), full);
    rig.shared.sent.lock().unwrap().clear();
    dev.set_option(FAN, &full, &limit()).unwrap();
    assert_eq!(*rig.shared.sent.lock().unwrap(), [MODE, DUTY, MODE, FULL, MODE, DUTY, MODE]);
    let offer = fan(&*dev).unwrap();
    let OptionKind::Choice(choices) = offer.kind else { panic!() };
    assert!(choices.iter().all(|c| !c.id.starts_with("full.")));
    rig.shared.sent.lock().unwrap().clear();
    for expired in [full, old_auto] {
        assert_eq!(dev.set_option(FAN, &expired, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
    assert!(rig.shared.sent.lock().unwrap().is_empty());
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "fan.duty"), Some(100.0));
    assert_eq!(find(&sample, "fan.rpm"), Some(968.0));
    let auto = action(&*dev, "auto.");
    rig.shared.sent.lock().unwrap().clear();
    dev.set_option(FAN, &auto, &limit()).unwrap();
    assert_eq!(*rig.shared.sent.lock().unwrap(), [MODE, DUTY, MODE, AUTO, MODE]);
    assert!(fan(&*dev).is_none());
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "fan.manual"), Some(0.0));
    assert_eq!(find(&sample, "fan.duty"), None);
    assert!(fan(&*dev).is_none());
    assert_eq!(dev.set_option(FAN, &auto, &limit()).unwrap_err().fault, Fault::NotAllowed);
}

#[test]
fn skipped_missing_or_changed_readings_retire_both_choices() {
    for fault in 0..6 {
        let (rig, dev) = manual();
        let old = action(&*dev, "full.");
        rig.shared.intercept(move |_, cmd, reply| match (fault, cmd) {
            (0, MODE) => reply[3] = 0,
            (1, MODE) => reply[3] = 2,
            (2, DUTY) => reply[3] = 101,
            (3, DUTY) => reply.clear(),
            (4, DUTY) => reply[3] = 60,
            _ => {}
        });
        let budget = if fault == 5 { Limit::time_only(Duration::from_millis(240)) } else { limit() };
        dev.read(&budget).unwrap();
        assert_eq!(fan(&*dev).is_some(), fault == 4);
        rig.shared.intercept(|_, _, _| ());
        dev.read(&limit()).unwrap();
        assert!(!fan(&*dev).unwrap().kind.fits(&old));
        assert_eq!(dev.set_option(FAN, &old, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
}

#[test]
fn preflight_must_match_the_original_manual_request_on_a_quiet_wire() {
    for fault in 0..7 {
        let (rig, dev) = manual();
        let full = action(&*dev, "full.");
        let second = AtomicBool::new(false);
        rig.shared.intercept(move |fake, cmd, reply| match (fault, cmd) {
            (0, MODE) => reply[3] = 0,
            (1, MODE) if second.swap(true, Ordering::Relaxed) => reply[3] = 0,
            (2, DUTY) => reply[3] = 50,
            (3, MODE) => reply[2] = 0,
            (4, DUTY) => reply.clear(),
            (5, MODE) if second.swap(true, Ordering::Relaxed) => fake.queue(reply.clone()),
            (6, MODE) => reply[3..5].copy_from_slice(&[2, 0xf8]),
            _ => {}
        });
        let error = dev.set_option(FAN, &full, &limit()).unwrap_err();
        assert_eq!(error.fault, if fault == 4 { Fault::Timeout } else { Fault::BadReply });
        assert!(!error.message.contains("may have changed"));
        assert!(rig.shared.sent.lock().unwrap().iter().all(|cmd| cmd[0] == 3));
        assert!(fan(&*dev).is_none());
        assert_eq!(dev.set_option(FAN, &full, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
}

#[test]
fn ambiguous_write_or_readback_never_retries_or_claims_success() {
    for (prefix, command) in [("full.", FULL), ("auto.", AUTO)] {
        for fault in 0..6 {
            let (rig, dev) = manual();
            let selected = action(&*dev, prefix);
            rig.shared.intercept(move |fake, cmd, reply| {
                let step = fake.sent.lock().unwrap().len();
                match (fault, step) {
                    (0, 4) => reply.clear(),
                    (1, 4) => reply[2] = 0,
                    (2, 4) => fake.queue(reply.clone()),
                    (3, 5) => reply.clear(),
                    (4, 5) => reply.truncate(64),
                    (5, 5) if command == AUTO => reply[3] = 1,
                    (5, 6) if cmd == DUTY => reply[3] = 45,
                    _ => {}
                }
            });
            let error = dev.set_option(FAN, &selected, &limit()).unwrap_err();
            assert_eq!(error.fault, if matches!(fault, 0 | 3) { Fault::Timeout } else { Fault::BadReply });
            assert!(error.message.contains("may have changed"));
            assert!(fan(&*dev).is_none());
            assert!(dev.set_option(FAN, &selected, &limit()).is_err());
            let sent = rig.shared.sent.lock().unwrap();
            assert_eq!(sent.iter().copied().filter(|cmd| cmd[0] == 2).collect::<Vec<_>>(), [command]);
        }
    }
}

#[test]
fn a_lost_acknowledgement_allows_recovery_only_after_a_fresh_poll_and_choice() {
    let (rig, dev) = manual();
    dev.set_option("psu.checkFan", &OptionValue::Switch(true), &limit()).unwrap();
    dev.set_option("psu.readLimits", &OptionValue::Switch(true), &limit()).unwrap();
    let old_auto = action(&*dev, "auto.");
    rig.shared.intercept(|_, cmd, reply| {
        if cmd == FULL {
            reply.clear();
        }
    });
    assert_eq!(dev.set_option(FAN, &action(&*dev, "full."), &limit()).unwrap_err().fault, Fault::Timeout);
    assert_eq!(*rig.shared.sent.lock().unwrap(), [MODE, DUTY, MODE, FULL]);
    assert!(fan(&*dev).is_none());
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "fan.duty"), Some(100.0));
    assert_eq!(find(&sample, "fan.zeroAtDuty"), Some(0.0));
    assert_eq!(find(&sample, "12v.current.high"), Some(85.0));
    assert_eq!(dev.set_option(FAN, &old_auto, &limit()).unwrap_err().fault, Fault::NotAllowed);
    rig.shared.sent.lock().unwrap().clear();
    dev.set_option(FAN, &action(&*dev, "auto."), &limit()).unwrap();
    assert_eq!(*rig.shared.sent.lock().unwrap(), [MODE, DUTY, MODE, AUTO, MODE]);
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "fan.manual"), Some(0.0));
    assert_eq!(find(&sample, "fan.zeroAtDuty"), None);
    assert!(fan(&*dev).is_none());
}

#[test]
fn stop_or_unplug_during_an_action_ends_io_immediately() {
    for (prefix, count) in [("full.", 7), ("auto.", 5)] {
        for at in 1..=count {
            for unplug in [false, true] {
                let (rig, dev) = manual();
                let stop = Stop::new();
                let deadline = Limit::new(Duration::from_secs(2), &stop);
                rig.shared.intercept(move |fake, _, _| {
                    if fake.sent.lock().unwrap().len() == at {
                        if unplug {
                            fake.lost.store(true, Ordering::Release);
                        } else {
                            stop.yield_control();
                        }
                    }
                });
                let error = dev.set_option(FAN, &action(&*dev, prefix), &deadline).unwrap_err();
                assert_eq!(error.fault, if unplug { Fault::ConnectionLost } else { Fault::Stopped });
                assert_eq!(rig.shared.closed.load(Ordering::Acquire), unplug);
                assert!(fan(&*dev).is_none());
                dev.close();
                assert_eq!(rig.shared.sent.lock().unwrap().len(), at);
            }
        }
    }
}

#[test]
fn simultaneous_actions_and_monitoring_cannot_reuse_a_choice_or_interleave() {
    let (rig, dev) = manual();
    let full = action(&*dev, "full.");
    let auto = action(&*dev, "auto.");
    rig.shared.intercept(|_, _, _| thread::yield_now());
    thread::scope(|scope| {
        let first = scope.spawn(|| dev.set_option(FAN, &full, &limit()));
        let second = scope.spawn(|| dev.set_option(FAN, &auto, &limit()));
        dev.read(&limit()).unwrap();
        assert_ne!(first.join().unwrap().is_ok(), second.join().unwrap().is_ok());
    });
    let sent = rig.shared.sent.lock().unwrap();
    assert_eq!(sent.iter().filter(|cmd| matches!(**cmd, FULL | AUTO)).count(), 1);
    assert!(
        sent.windows(7).any(|s| s == [MODE, DUTY, MODE, FULL, MODE, DUTY, MODE])
            || sent.windows(5).any(|s| s == [MODE, DUTY, MODE, AUTO, MODE])
    );
}
