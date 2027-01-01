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
    option::{OptionKind, OptionValue, Options},
    sensor::SensorKind,
};

use super::{fake::*, find};

const CURVE: &str = "psu.fanCurve";
const FAN: &str = "psu.fanAction";
const POINTS: &str = "30:40,45:70,60:100";
const VRM: [u8; 3] = [3, 0x8d, 0];
const CASE: [u8; 3] = [3, 0x8e, 0];
const MODE: [u8; 3] = [3, 0xf0, 0];
const DUTY: [u8; 3] = [3, 0x3b, 0];
const RPM: [u8; 3] = [3, 0x90, 0];
const PREFLIGHT: [[u8; 3]; 7] = [VRM, CASE, MODE, DUTY, RPM, DUTY, MODE];

fn text(s: &str) -> OptionValue {
    OptionValue::Choice(s.into())
}

fn choice(dev: &dyn MeterDevice, prefix: &str) -> Option<OptionValue> {
    let item = dev.options().into_iter().find(|o| o.id == FAN)?;
    assert_eq!(item.value, text("keep"));
    let OptionKind::Choice(choices) = item.kind else { panic!() };
    choices.into_iter().find(|c| c.id.starts_with(prefix)).map(|c| OptionValue::Choice(c.id))
}

fn configured(rig: &Rig, duty: u8, curve: &str) -> Arc<dyn MeterDevice> {
    *rig.shared.fan.lock().unwrap() = Some(Fan { manual: true, duty });
    let options = Options::from([(CURVE.into(), text(curve)), ("psu.readRails".into(), OptionValue::Switch(false))]);
    rig.family.open("psu-hid:abc", &options, &limit()).unwrap().unwrap()
}

fn arm(dev: &dyn MeterDevice) -> OptionValue {
    dev.read(&limit()).unwrap();
    let start = choice(dev, "boost.").unwrap();
    dev.set_option(FAN, &start, &limit()).unwrap();
    assert!(choice(dev, "boost.").is_none());
    assert!(choice(dev, "stop.").is_some());
    start
}

fn armed() -> (Rig, Arc<dyn MeterDevice>) {
    let rig = Rig::new(0x1c0d);
    let dev = configured(&rig, 45, POINTS);
    arm(&*dev);
    rig.shared.sent.lock().unwrap().clear();
    (rig, dev)
}

fn writes(rig: &Rig) -> Vec<[u8; 3]> {
    rig.shared.sent.lock().unwrap().iter().copied().filter(|c| c[0] == 2 && c[1] != 0).collect()
}

fn heat(rig: &Rig, vrm: u8, case: u8) {
    rig.shared.intercept(move |_, cmd, r| match cmd {
        VRM => r[3..5].copy_from_slice(&[vrm, 0]),
        CASE => r[3..5].copy_from_slice(&[case, 0]),
        _ => {}
    });
}

#[test]
fn live_curve_tracks_both_probes_but_only_raises_a_confirmed_floor() {
    let rig = Rig::new(0x1c0d);
    let dev = configured(&rig, 45, POINTS);
    let option = dev.options().into_iter().find(|o| o.id == CURVE).unwrap();
    assert_eq!(option.value, text(POINTS));
    assert_eq!(option.usual, text(""));
    assert_eq!(option.kind, OptionKind::Text { max: 80 });
    assert!(!option.is_kept && !option.reopens);
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "fan.curveDuty"), Some(47.0));
    assert_eq!(find(&sample, "fan.curveActive"), Some(0.0));
    assert!(writes(&rig).is_empty());
    let start = choice(&*dev, "boost.").unwrap();
    rig.shared.sent.lock().unwrap().clear();
    dev.set_option(FAN, &start, &limit()).unwrap();
    assert_eq!(*rig.shared.sent.lock().unwrap(), PREFLIGHT);
    assert!(dev.set_option(FAN, &start, &limit()).is_err());
    let stop = choice(&*dev, "stop.").unwrap();

    let sample = dev.read(&limit()).unwrap();
    assert!(rig.shared.sent.lock().unwrap().ends_with(&[
        VRM,
        CASE,
        MODE,
        DUTY,
        RPM,
        DUTY,
        MODE,
        [2, 0x3b, 47],
        MODE,
        DUTY,
        RPM,
        DUTY,
        MODE,
    ]));
    for (id, kind, value) in [
        ("fan.curveDuty", SensorKind::Load, 47.0),
        ("fan.curveActive", SensorKind::Switch, 1.0),
        ("fan.duty", SensorKind::Load, 47.0),
        ("fan.manual", SensorKind::Switch, 1.0),
        ("fan.rpm", SensorKind::Speed, 968.0),
        ("fan.zeroAtDuty", SensorKind::Switch, 0.0),
    ] {
        assert_eq!(sample.iter().filter(|m| m.id == id).map(|m| (m.kind, m.value)).collect::<Vec<_>>(), [(kind, value)]);
    }
    for (vrm, case, target, request) in [(33, 29, 46, 47), (29, 45, 70, 70), (45, 45, 70, 70), (24, 22, 40, 70), (50, 30, 80, 80)] {
        heat(&rig, vrm, case);
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(find(&sample, "fan.curveDuty"), Some(f64::from(target)));
        assert_eq!(find(&sample, "fan.duty"), Some(f64::from(request)));
        assert_eq!(find(&sample, "fan.curveActive"), Some(1.0));
    }
    assert_eq!(choice(&*dev, "stop."), Some(stop.clone()));
    rig.shared.sent.lock().unwrap().clear();
    dev.set_option(FAN, &stop, &limit()).unwrap();
    assert!(dev.set_option(FAN, &stop, &limit()).is_err());
    assert!(rig.shared.sent.lock().unwrap().is_empty());
    heat(&rig, 75, 65);
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "fan.duty"), Some(80.0));
    assert_eq!(find(&sample, "fan.curveActive"), Some(0.0));
    assert_eq!(find(&sample, "fan.curveDuty"), Some(100.0));
    assert!(writes(&rig).is_empty());
    assert!(dev.set_option(FAN, &start, &limit()).is_err());
    dev.set_option(FAN, &choice(&*dev, "auto.").unwrap(), &limit()).unwrap();
    assert_eq!(writes(&rig), [[2, 0xf0, 0]]);
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(find(&sample, "fan.manual"), Some(0.0));
    assert_eq!(find(&sample, "fan.curveDuty"), Some(100.0));
    assert!(choice(&*dev, "boost.").is_none());
}

#[test]
fn new_connection_saved_actions_wrong_types_and_invalid_curves_cannot_arm() {
    let first = Rig::new(0x1c0d);
    let old = configured(&first, 45, POINTS);
    let start = arm(&*old);
    old.close();
    assert!(writes(&first).is_empty());
    let rig = Rig::new(0x1c0d);
    *rig.shared.fan.lock().unwrap() = Some(Fan { manual: true, duty: 45 });
    let saved = Options::from([(CURVE.into(), text(POINTS)), (FAN.into(), start.clone())]);
    let dev = rig.family.open("psu-hid:abc", &saved, &limit()).unwrap().unwrap();
    let readings = dev.read(&limit()).unwrap();
    assert_eq!(find(&readings, "fan.curveActive"), Some(0.0));
    assert_eq!(find(&readings, "fan.curveDuty"), Some(47.0));
    for value in [start, text("boost"), text("boost.123"), OptionValue::Switch(true), OptionValue::Number(92)] {
        assert_eq!(dev.set_option(FAN, &value, &limit()).unwrap_err().fault, Fault::NotAllowed);
    }
    assert!(writes(&rig).is_empty());
    for value in [text("30:20,60:100"), text("30:40,60:90"), text("30:75,20:100"), OptionValue::Number(80)] {
        let rig = Rig::new(0x1c0d);
        let options = Options::from([(CURVE.into(), value.clone())]);
        let dev = rig.family.open("psu-hid:abc", &options, &limit()).unwrap().unwrap();
        assert_eq!(find(&dev.read(&limit()).unwrap(), "fan.curveDuty"), None);
        assert_eq!(dev.set_option(CURVE, &value, &limit()).unwrap_err().fault, Fault::NotAllowed);
        assert!(choice(&*dev, "boost.").is_none());
        assert!(writes(&rig).is_empty());
    }
}

#[test]
fn clearing_replacing_or_rejecting_an_edit_retires_stop_and_start_permissions() {
    for curve in ["", "20:90,40:100", "bad"] {
        let (rig, dev) = armed();
        let stop = choice(&*dev, "stop.").unwrap();
        assert_eq!(dev.set_option(CURVE, &text(curve), &limit()).is_ok(), curve != "bad");
        assert!(dev.set_option(FAN, &stop, &limit()).is_err());
        assert!(rig.shared.sent.lock().unwrap().is_empty());
        let readings = dev.read(&limit()).unwrap();
        assert_ne!(find(&readings, "fan.curveActive"), Some(1.0));
        assert_eq!(find(&readings, "fan.curveDuty").is_some(), curve == "20:90,40:100");
        assert_eq!(choice(&*dev, "boost.").is_some(), curve == "20:90,40:100");
        assert!(writes(&rig).is_empty());
    }
}

#[test]
fn unsupported_mismatched_or_duplicate_devices_can_preview_only() {
    for pid in [0x1c03, 0x1c04, 0x1c09, 0x1c05, 0x1c0d] {
        let rig = Rig::new(pid);
        if pid == 0x1c0d {
            let mut list = rig.hid.infos.lock().unwrap();
            let mut other = list[0].clone();
            other.path = "duplicate".into();
            list.push(other);
        }
        let dev = configured(&rig, 45, POINTS);
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(find(&sample, "fan.curveDuty"), Some(47.0));
        assert_eq!(find(&sample, "fan.curveActive"), None);
        assert!(dev.options().iter().all(|o| o.id != FAN));
        assert!(dev.set_option(FAN, &text("boost.123"), &limit()).is_err());
        assert!(writes(&rig).is_empty());
    }
}

#[test]
fn a_boost_requires_canonical_manual_duty_motion_and_both_temperatures() {
    for fault in 0..11 {
        let rig = Rig::new(0x1c0d);
        let dev = configured(&rig, 45, POINTS);
        rig.shared.intercept(move |_, cmd, r| match (fault, cmd) {
            (0, MODE) => r[3] = 0,
            (1, MODE) => r[3..5].copy_from_slice(&[2, 0xf8]),
            (2, DUTY) => r[3..5].copy_from_slice(&[90, 0xf8]), // LINEAR11 45, first byte 90
            (3, DUTY) => r[3] = 29,
            (4, DUTY) => r[3] = 100,
            (5, DUTY) => r[3] = 0,
            (6, RPM) => r[3..5].fill(0),
            (7, RPM) => r[2] = 0,
            (8, CASE) => r[2] = 0,
            (9, VRM) => r[3..5].fill(0),
            (10, VRM) => r[3..5].copy_from_slice(&[151, 0]),
            _ => {}
        });
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(find(&sample, "fan.curveActive"), Some(0.0));
        assert_eq!(find(&sample, "fan.curveDuty").is_none(), fault >= 8);
        assert!(choice(&*dev, "boost.").is_none());
        assert!(writes(&rig).is_empty());
    }
}

#[test]
fn preflight_must_independently_confirm_every_start_and_increase() {
    // A poll without rails has six main and six status requests.
    for starting in [true, false] {
        for step in 1..=7 {
            let rig = Rig::new(0x1c0d);
            let dev = configured(&rig, 45, POINTS);
            dev.read(&limit()).unwrap();
            let start = choice(&*dev, "boost.").unwrap();
            if !starting {
                dev.set_option(FAN, &start, &limit()).unwrap();
            }
            rig.shared.sent.lock().unwrap().clear();
            rig.shared.intercept(move |fake, cmd, r| {
                if fake.sent.lock().unwrap().len() == step + if starting { 0 } else { 12 } {
                    assert_eq!(cmd, PREFLIGHT[step - 1]);
                    match cmd {
                        DUTY => r[3] = 55,
                        MODE => r[3] = 0,
                        RPM => r[3..5].fill(0),
                        VRM | CASE => r[2] = 0,
                        _ => panic!(),
                    }
                }
            });
            let error = if starting { dev.set_option(FAN, &start, &limit()).unwrap_err() } else { dev.read(&limit()).unwrap_err() };
            assert_eq!(error.fault, Fault::BadReply);
            assert!(dev.options().iter().all(|o| o.id != FAN));
            heat(&rig, 80, 40);
            assert_eq!(find(&dev.read(&limit()).unwrap(), "fan.curveActive"), Some(0.0));
            assert!(dev.set_option(FAN, &start, &limit()).is_err());
            assert!(writes(&rig).is_empty());
        }
    }
}

#[test]
fn both_thermal_samples_must_support_an_increase_and_full_speed_ends_the_session() {
    let (rig, dev) = armed();
    for (first, second, duty) in [(50, 30, 45), (45, 35, 50), (40, 60, 60), (60, 60, 100)] {
        let seen = AtomicBool::new(false);
        rig.shared.intercept(move |_, cmd, r| {
            if cmd == VRM {
                let temp = if seen.swap(true, Ordering::Relaxed) { second } else { first };
                r[3..5].copy_from_slice(&[temp, 0]);
            }
        });
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(find(&sample, "fan.duty"), Some(f64::from(duty)));
        assert_eq!(find(&sample, "fan.curveActive"), Some(f64::from(duty != 100)));
    }
    assert_eq!(writes(&rig), [[2, 0x3b, 50], [2, 0x3b, 60], [2, 0x3b, 100]]);
    assert!(choice(&*dev, "stop.").is_none());
    assert!(choice(&*dev, "boost.").is_none());
    assert!(choice(&*dev, "auto.").is_some());
}

#[test]
fn missing_data_external_changes_or_short_budget_require_new_consent() {
    for fault in 0..12 {
        let (rig, dev) = armed();
        let old_stop = choice(&*dev, "stop.").unwrap();
        rig.shared.intercept(move |fake, cmd, r| match (fault, cmd) {
            (0, CASE) | (1, VRM) => r[2] = 0,
            (2, MODE) => r[3] = 0,
            (3, DUTY) => r[3] = 40,
            (4, DUTY) => r[3] = 75,
            (5, RPM) if fake.sent.lock().unwrap().len() == 5 => r[2] = 0,
            (6, RPM) if fake.sent.lock().unwrap().len() == 9 => r[3..5].fill(0),
            (7, DUTY) => r.clear(),
            (8, [3, 0xd8, 0]) => r.clear(),
            (9, MODE) => r[3..5].copy_from_slice(&[2, 0xf8]),
            (10, DUTY) => r[3..5].copy_from_slice(&[90, 0xf8]),
            _ => {}
        });
        let budget = if fault == 11 { Limit::time_only(Duration::from_millis(240)) } else { limit() };
        let sample = dev.read(&budget).unwrap();
        assert_eq!(find(&sample, "fan.curveActive"), Some(0.0));
        assert!(dev.set_option(FAN, &old_stop, &limit()).is_err());
        heat(&rig, 85, 75);
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(find(&sample, "fan.curveActive"), Some(0.0));
        assert!(choice(&*dev, "boost.").is_some());
        assert!(writes(&rig).is_empty());
    }
}

#[test]
fn ambiguous_writes_and_bad_readbacks_never_retry_or_rollback() {
    for fault in 0..9 {
        let (rig, dev) = armed();
        rig.shared.intercept(move |fake, _, r| {
            let step = fake.sent.lock().unwrap().len();
            match (fault, step) {
                (0, 20) | (1, 21) => r.clear(),
                (2, 20) => r[2] = 0,
                (3, 20) => fake.queue(r.clone()),
                (4, 21) | (5, 25) => r[3] = 0,
                (6, 22) | (7, 24) => r[3] = 45,
                (8, 23) => r[3..5].fill(0),
                _ => {}
            }
        });
        let error = dev.read(&limit()).unwrap_err();
        assert!(error.message.contains("may have changed"));
        assert!(dev.options().iter().all(|o| o.id != FAN));
        heat(&rig, 65, 55);
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(find(&sample, "fan.duty"), Some(47.0));
        assert_eq!(find(&sample, "fan.curveActive"), Some(0.0));
        assert_eq!(writes(&rig), [[2, 0x3b, 47]]);
        dev.set_option(FAN, &choice(&*dev, "auto.").unwrap(), &limit()).unwrap();
        assert_eq!(writes(&rig), [[2, 0x3b, 47], [2, 0xf0, 0]]);
    }
}

#[test]
fn cancellation_and_removal_at_every_boost_step_stop_all_further_traffic() {
    for at in 1..=25 {
        for lost in [false, true] {
            let (rig, dev) = armed();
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
            assert!(dev.options().iter().all(|o| o.id != FAN));
            assert_eq!(rig.shared.closed.load(Ordering::Acquire), lost);
            dev.close();
            assert_eq!(rig.shared.sent.lock().unwrap().len(), at);
            assert_eq!(writes(&rig).len(), usize::from(at >= 20));
        }
    }
}

#[test]
fn interrupted_thread_cannot_reuse_a_session_or_attempt_a_rescue_write() {
    for at in [1, 19, 20, 25] {
        let (rig, dev) = armed();
        rig.shared.intercept(move |fake, _, _| {
            let step = fake.sent.lock().unwrap().len();
            if step == at {
                panic!("simulated worker failure");
            }
        });
        let worker = dev.clone();
        assert!(thread::spawn(move || worker.read(&limit())).join().is_err());
        assert!(choice(&*dev, "stop.").is_none());
        assert!(dev.read(&limit()).unwrap_err().is_lost());
        assert!(rig.shared.closed.load(Ordering::Acquire));
        assert_eq!(rig.shared.sent.lock().unwrap().len(), at);
        assert_eq!(writes(&rig).len(), usize::from(at >= 20));
    }
}

#[test]
fn simultaneous_polls_cannot_issue_duplicate_increases_or_run_after_stop() {
    let (rig, dev) = armed();
    rig.shared.intercept(|_, _, _| thread::yield_now());
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| dev.read(&limit()).unwrap());
        }
    });
    assert_eq!(writes(&rig), [[2, 0x3b, 47]]);
    let stop = choice(&*dev, "stop.").unwrap();
    dev.set_option(FAN, &stop, &limit()).unwrap();
    heat(&rig, 80, 80);
    dev.read(&limit()).unwrap();
    assert_eq!(writes(&rig), [[2, 0x3b, 47]]);
}

#[test]
fn an_expired_poll_or_failed_optional_pass_disarms_even_before_any_boost_traffic() {
    for expired in [false, true] {
        let (rig, dev) = armed();
        if expired {
            assert_eq!(dev.read(&Limit::time_only(Duration::ZERO)).unwrap_err().fault, Fault::Timeout);
            assert!(rig.shared.sent.lock().unwrap().is_empty());
        } else {
            for id in ["psu.readRails", "psu.readLimits"] {
                dev.set_option(id, &OptionValue::Switch(true), &limit()).unwrap();
            }
            rig.shared.intercept(|_, cmd, reply| {
                if cmd == [3, 0x44, 0] {
                    reply.clear();
                }
            });
            let sample = dev.read(&limit()).unwrap();
            assert_eq!(find(&sample, "fan.curveActive"), Some(0.0));
            assert_eq!(find(&sample, "fan.curveDuty"), Some(47.0));
        }
        assert!(choice(&*dev, "stop.").is_none());
        heat(&rig, 80, 60);
        assert_eq!(find(&dev.read(&limit()).unwrap(), "fan.curveActive"), Some(0.0));
        assert!(writes(&rig).is_empty());
    }
}

#[test]
fn existing_recovery_and_full_speed_choices_also_stop_tracking() {
    for (prefix, command) in [("auto.", [2, 0xf0, 0]), ("full.", [2, 0x3b, 100])] {
        let (rig, dev) = armed();
        let stop = choice(&*dev, "stop.").unwrap();
        dev.set_option(FAN, &choice(&*dev, prefix).unwrap(), &limit()).unwrap();
        assert!(dev.set_option(FAN, &stop, &limit()).is_err());
        heat(&rig, 85, 80);
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(find(&sample, "fan.curveActive"), Some(0.0));
        assert_eq!(writes(&rig), [command]);
        assert!(choice(&*dev, "boost.").is_none());
    }
}
