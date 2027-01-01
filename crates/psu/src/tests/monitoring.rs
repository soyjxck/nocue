// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

use nocue_core::{
    device::{Family, Fault, MeterDevice},
    limit::{Limit, Stop},
    option::{OptionValue, Options},
    sensor::SensorKind::{Current, Load, Switch, Voltage},
};

use super::{fake::*, find};

const RAILS: &str = "psu.readRails";
const LIMITS: &str = "psu.readLimits";
const CHECK_FAN: &str = "psu.checkFan";
const FAN: &str = "psu.fanAction";
const RPM: [u8; 3] = [3, 0x90, 0];
const MODE: [u8; 3] = [3, 0xf0, 0];
const DUTY: [u8; 3] = [3, 0x3b, 0];

fn enabled(rig: &Rig, options: &[&str]) -> Arc<dyn MeterDevice> {
    let saved = options.iter().map(|&id| (id.to_owned(), OptionValue::Switch(true))).collect();
    rig.family.open("psu-hid:abc", &saved, &limit()).unwrap().unwrap()
}

#[test]
fn both_checks_are_opt_in_and_limits_never_override_disabled_rails() {
    let rig = Rig::new(0x1c0d);
    let saved = Options::from([(LIMITS.into(), OptionValue::Number(1)), (CHECK_FAN.into(), OptionValue::Choice("yes".into()))]);
    let dev = rig.family.open("psu-hid:abc", &saved, &limit()).unwrap().unwrap();
    for id in [LIMITS, CHECK_FAN] {
        let option = dev.options().into_iter().find(|o| o.id == id).unwrap();
        assert_eq!(option.value, OptionValue::Switch(false));
        assert_eq!(option.value, option.usual);
        assert!(!option.is_kept && !option.reopens);
        assert_eq!(dev.set_option(id, &OptionValue::Number(1), &limit()).unwrap_err().fault, Fault::NotAllowed);
        dev.set_option(id, &OptionValue::Switch(true), &limit()).unwrap();
    }
    dev.set_option(RAILS, &OptionValue::Switch(false), &limit()).unwrap();
    assert_eq!(rig.shared.sent.lock().unwrap().len(), 1);
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "12v.voltage.low"), None);
    assert_eq!(find(&sample, "fan.zeroAtDuty"), Some(0.0));
    assert!(rig.shared.sent.lock().unwrap().iter().all(|cmd| !matches!(cmd, [2, ..] | [3, 0x40 | 0x44 | 0x46, 0])));
    dev.set_option(RAILS, &OptionValue::Switch(true), &limit()).unwrap();
    assert_eq!(find(&dev.read(&limit()).unwrap(), "12v.current.high"), Some(85.0));
    for id in [LIMITS, CHECK_FAN] {
        dev.set_option(id, &OptionValue::Switch(false), &limit()).unwrap();
    }
    rig.shared.sent.lock().unwrap().clear();
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "12v.current.high"), None);
    assert_eq!(find(&sample, "fan.zeroAtDuty"), None);
    assert_eq!(rig.shared.sent.lock().unwrap().len(), 27);
}

#[test]
fn separate_guarded_reads_of_reported_limits_never_write_them() {
    let rig = Rig::new(0x1c0d);
    let dev = enabled(&rig, &[LIMITS]);
    let sample = dev.read(&limit()).unwrap();
    for (key, low, high, amps) in [("12v", 8.40625, 15.59375, 85.0), ("5v", 3.5, 6.5, 40.0), ("3v3", 2.3125, 4.296875, 40.0)] {
        let volts = find(&sample, &format!("{key}.voltage")).unwrap();
        let current = find(&sample, &format!("{key}.current")).unwrap();
        for (quantity, kind, value) in [
            ("voltage.low", Voltage, low),
            ("voltage.high", Voltage, high),
            ("current.high", Current, amps),
            ("voltage.margin", Voltage, (volts - low).min(high - volts)),
            ("current.load", Load, 100.0 * current / amps),
        ] {
            let id = format!("{key}.{quantity}");
            let reading = sample.iter().find(|m| m.id == id).unwrap();
            assert_eq!((reading.kind, reading.value), (kind, value), "{id}");
        }
    }
    let mut expected = Vec::new();
    for page in 0..3 {
        expected.extend([[2, 0, page], [3, 0x8b, 0], [3, 0x44, 0], [3, 0x40, 0], [3, 0x46, 0], [3, 0x8b, 0]]);
        if page != 0 {
            expected.push([2, 0, 0]);
        }
    }
    assert_eq!(&rig.shared.sent.lock().unwrap()[28..], &expected);
    assert_eq!(rig.shared.page.load(Ordering::Acquire), 0);
}

#[test]
fn a_missing_or_invalid_limit_does_not_reuse_a_previous_value_or_mask_other_rails() {
    let rig = Rig::new(0x1c0d);
    let dev = enabled(&rig, &[LIMITS]);
    assert_eq!(find(&dev.read(&limit()).unwrap(), "12v.current.high"), Some(85.0));
    for (reg, raw, missing, present) in [
        (0x44, None, "voltage.low", "voltage.high"),
        (0x44, Some(12_u16), "voltage.low", "voltage.high"),
        (0x44, Some(1), "voltage.low", "voltage.high"),
        (0x40, Some(12), "voltage.high", "voltage.low"),
        (0x40, Some(1000), "voltage.high", "voltage.low"),
        (0x46, Some(0), "current.high", "voltage.margin"),
        (0x46, Some(201), "current.high", "voltage.margin"),
        (0x46, Some(0xffff), "current.high", "voltage.margin"),
        (0x8c, None, "current", "current.high"),
    ] {
        rig.shared.intercept(move |fake, cmd, r| {
            if cmd == [3, reg, 0] && fake.page.load(Ordering::Acquire) == 0 {
                match raw {
                    Some(word) => r[3..5].copy_from_slice(&word.to_le_bytes()),
                    None => r[2] = 0,
                }
            }
        });
        let sample = dev.read(&limit()).unwrap();
        let dependent = if reg == 0x46 || reg == 0x8c { "current.load" } else { "voltage.margin" };
        assert_eq!(find(&sample, &format!("12v.{missing}")), None);
        assert_eq!(find(&sample, &format!("12v.{dependent}")), None);
        assert!(find(&sample, &format!("12v.{present}")).is_some());
        assert!(find(&sample, &format!("5v.{dependent}")).is_some());
    }
}

#[test]
fn comparisons_keep_negative_voltage_margin_zero_current_and_over_limit_load() {
    let rig = Rig::new(0x1c0d);
    let dev = enabled(&rig, &[LIMITS]);
    rig.shared.intercept(|fake, cmd, r| {
        let raw: u16 = match (fake.page.load(Ordering::Acquire), cmd) {
            (0, [3, 0x8b, 0]) => 10,
            (0, [3, 0x44, 0]) => 11,
            (0, [3, 0x46, 0]) => 10,
            (1, [3, 0x8c, 0]) => 0,
            _ => return,
        };
        r[3..5].copy_from_slice(&raw.to_le_bytes());
    });
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "12v.voltage.margin"), Some(-1.0));
    assert_eq!(find(&sample, "12v.current.load"), Some(107.5));
    assert_eq!(find(&sample, "5v.current.load"), Some(0.0));
}

#[test]
fn short_budget_or_silent_limit_keeps_primary_readings_and_stops_further_traffic() {
    let rig = Rig::new(0x1c0d);
    let dev = enabled(&rig, &[LIMITS]);
    let sample = dev.read(&Limit::time_only(Duration::from_millis(240))).unwrap();
    assert_eq!(find(&sample, "3v3.power"), Some(1.5));
    assert_eq!(find(&sample, "12v.current.high"), None);
    assert_eq!(rig.shared.sent.lock().unwrap().len(), 24);
    rig.shared.intercept(|_, cmd, r| {
        if cmd == [3, 0x46, 0] {
            r.clear();
        }
    });
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "temperature.max"), Some(33.5));
    assert_eq!(find(&sample, "fan.duty"), Some(27.0));
    assert_eq!(find(&sample, "3v3.current"), Some(0.5625));
    assert_eq!(find(&sample, "12v.voltage.low"), None);
    assert_eq!(rig.shared.sent.lock().unwrap().last(), Some(&[3, 0x46, 0]));
    assert!(dev.options().iter().all(|o| o.id != FAN));
    rig.shared.intercept(|_, _, _| ());
    assert_eq!(find(&dev.read(&limit()).unwrap(), "12v.current.high"), Some(85.0));
}

#[test]
fn a_page_change_during_limit_reads_stops_without_a_page_reset_or_fan_choice() {
    let rig = Rig::new(0x1c0d);
    let dev = enabled(&rig, &[LIMITS]);
    rig.shared.intercept(|fake, cmd, _| {
        if cmd == [3, 0x46, 0] && fake.page.load(Ordering::Acquire) == 1 {
            fake.page.store(2, Ordering::Release);
        }
    });
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
    assert_eq!(rig.shared.page.load(Ordering::Acquire), 2);
    assert_eq!(rig.shared.sent.lock().unwrap().last(), Some(&[3, 0x8b, 0]));
    assert!(dev.options().iter().all(|o| o.id != FAN));
}

#[test]
fn either_missing_voltage_check_suppresses_the_whole_set_of_limits_for_that_rail() {
    for at in 0..4 {
        let rig = Rig::new(0x1c0d);
        let dev = enabled(&rig, &[LIMITS]);
        let count = AtomicU8::new(0);
        rig.shared.intercept(move |fake, cmd, r| {
            if cmd == [3, 0x8b, 0] && fake.page.load(Ordering::Acquire) == 1 && count.fetch_add(1, Ordering::Relaxed) == at {
                r[2] = 0;
            }
        });
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(find(&sample, "5v.voltage").is_some(), at >= 2);
        assert_eq!(find(&sample, "5v.voltage.low"), None);
        assert_eq!(find(&sample, "5v.current.high"), None);
        assert_eq!(find(&sample, "3v3.current.high"), Some(40.0));
        assert_eq!(rig.shared.page.load(Ordering::Acquire), 0);
    }
}

#[test]
fn late_limit_reply_after_a_timeout_is_discarded_before_a_fresh_poll() {
    let rig = Rig::new(0x1c0d);
    let dev = enabled(&rig, &[LIMITS]);
    rig.shared.intercept(|fake, cmd, r| {
        if cmd == [3, 0x40, 0] && fake.page.load(Ordering::Acquire) == 1 {
            r.clear();
        }
    });
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "12v.current.high"), Some(85.0));
    assert_eq!(find(&sample, "5v.voltage.low"), None);
    assert_eq!(find(&sample, "temperature.max"), Some(33.5));
    assert_eq!(rig.shared.page.load(Ordering::Acquire), 1);
    rig.shared.intercept(|_, _, _| ());
    let mut late = vec![0; 65];
    late[1..5].copy_from_slice(&[3, 0x40, 0xa0, 0xd1]);
    rig.shared.queue(late);
    rig.shared.sent.lock().unwrap().clear();
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
    assert!(rig.shared.sent.lock().unwrap().is_empty());
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "5v.voltage.high"), Some(6.5));
    assert_eq!(rig.shared.page.load(Ordering::Acquire), 0);
}

#[test]
fn fixed_request_check_uses_only_the_tachometer_between_matching_reads() {
    let rig = Rig::new(0x1c0d);
    let dev = enabled(&rig, &[CHECK_FAN]);
    for (rpm, zero) in [(0_u16, 1.0), (750, 0.0)] {
        rig.shared.sent.lock().unwrap().clear();
        let second = AtomicBool::new(false);
        rig.shared.intercept(move |_, cmd, r| {
            if cmd == RPM {
                if second.swap(true, Ordering::Relaxed) {
                    r[3..5].copy_from_slice(&rpm.to_le_bytes());
                } else if rpm == 750 {
                    r[2] = 0;
                }
            }
        });
        let sample = dev.read(&limit()).unwrap();
        assert!(rig.shared.sent.lock().unwrap().ends_with(&[MODE, DUTY, RPM, DUTY, MODE, [3, 0xd8, 0]]));
        assert_eq!(sample.iter().filter(|m| m.id == "fan.rpm").count(), 1);
        assert_eq!(find(&sample, "fan.rpm"), Some(f64::from(rpm)));
        assert!(sample.iter().any(|m| m.id == "fan.zeroAtDuty" && m.value == zero && m.kind == Switch));
    }
}

#[test]
fn no_fan_verdict_for_zero_duty_auto_unknown_changed_or_missing_values() {
    let rig = Rig::new(0x1c0d);
    let dev = enabled(&rig, &[CHECK_FAN]);
    for fault in 0..9 {
        rig.shared.sent.lock().unwrap().clear();
        let later = AtomicBool::new(false);
        rig.shared.intercept(move |_, cmd, r| match (fault, cmd) {
            (0, MODE) => r[3] = 0,
            (1, MODE) => r[3] = 2,
            (2, DUTY) => r[3] = 0,
            (3, DUTY) => r[3] = 101,
            (4, DUTY) if later.swap(true, Ordering::Relaxed) => r[3] = 70,
            (5, MODE) if later.swap(true, Ordering::Relaxed) => r[3] = 0,
            (6, RPM) if later.swap(true, Ordering::Relaxed) => r[2] = 0,
            (7, RPM) if later.swap(true, Ordering::Relaxed) => r[3..5].fill(0xff),
            (8, RPM) if later.swap(true, Ordering::Relaxed) => r.clear(),
            _ => {}
        });
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(find(&sample, "fan.zeroAtDuty"), None);
        assert_eq!(find(&sample, "fan.rpm"), Some(968.0));
        assert_eq!(find(&sample, "temperature.max"), Some(33.5));
        if fault < 4 {
            assert_eq!(rig.shared.sent.lock().unwrap().iter().filter(|&&cmd| cmd == RPM).count(), 1);
        }
        if matches!(fault, 4 | 5 | 8) {
            assert_eq!(find(&sample, "fan.duty"), None);
            assert!(dev.options().iter().all(|o| o.id != FAN));
        }
    }
}

#[test]
fn stop_or_unplug_during_extended_monitoring_never_sends_another_request() {
    for at in 25..=50 {
        for lost in [false, true] {
            let rig = Rig::new(0x1c0d);
            let dev = enabled(&rig, &[LIMITS, CHECK_FAN]);
            let stop = Stop::new();
            let deadline = Limit::new(Duration::from_secs(2), &stop);
            rig.shared.intercept(move |fake, _, _| {
                if fake.sent.lock().unwrap().len() == at {
                    if lost {
                        fake.lost.store(true, Ordering::Release);
                    } else {
                        stop.yield_control();
                    }
                }
            });
            let error = dev.read(&deadline).unwrap_err();
            assert_eq!(error.fault, if lost { Fault::ConnectionLost } else { Fault::Stopped });
            assert_eq!(rig.shared.sent.lock().unwrap().len(), at);
            assert_eq!(rig.shared.closed.load(Ordering::Acquire), lost);
            assert!(dev.options().iter().all(|o| o.id != FAN));
        }
    }
}
