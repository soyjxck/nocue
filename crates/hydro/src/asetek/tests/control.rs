// SPDX-License-Identifier: GPL-3.0-or-later
// liquidctl tests/test_asetek_pro.py, test_initialize_with_pump_mode and
// test_set_profile_of_all_fans (GPL-3.0-or-later).
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    config::CurvePoint,
    cooling::OwnRule::{self, Curve, Fixed},
    device::{ChannelKind, CoolerRescue, CoolingDevice, DeviceMode, Duties, Handback, Which},
};

use super::*;

struct Rig {
    family: AsetekCoolers,
    usb: Arc<dyn UsbSystem>,
    board: Arc<Mutex<Board>>,
    id: String,
}

impl Rig {
    fn new(pid: u16) -> Self {
        let (meter, board) = rig(&[pid]);
        board.lock().unwrap().cooling = true;
        let family = AsetekCoolers::new(meter.usb.clone());
        let id = family.find().unwrap().remove(0).id;
        Self { family, usb: meter.usb, board, id }
    }

    fn permit(&self, yes: bool) {
        self.family.permit(Some(&[(self.id.clone(), yes)].into()));
    }

    fn open(&self) -> DeviceResult<Arc<dyn CoolingDevice>> {
        self.family.open(&self.id, &Options::new(), &limit()).map(Option::unwrap)
    }

    fn take(&self) -> Arc<dyn CoolingDevice> {
        self.permit(true);
        self.open().unwrap()
    }

    fn sent(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.board.lock().unwrap().sent)
    }
}

fn rules(dev: &dyn CoolingDevice) -> BTreeMap<u8, OwnRule> {
    dev.channels().iter().map(|c| (c.index, if c.index == 0 { Fixed(75) } else { Fixed(35) })).collect()
}

fn curve(points: &[(f64, u8)]) -> OwnRule {
    Curve(points.iter().map(|&(t, p)| CurvePoint::new(t, p)).collect())
}

#[test]
fn consent_is_per_cooler_never_inherited_from_meters_or_recovery() {
    let rig = Rig::new(0x0c09);
    assert_eq!(rig.id, "asetek-cooling:0C09@abcd");
    let family = &rig.family;
    family.recover(&[rig.id.clone()].into());
    assert!(!family.is_concerned());
    assert_eq!(family.hand_back_one(&rig.id, &limit()), Handback::Done { rescued: false });
    assert_eq!(family.hand_back_one("asetek:0C09@abcd", &limit()), Handback::NoCooler);
    let wrong = [("asetek:0C09@abcd".into(), true), ("asetek-cooling:0C09@elsewhere".into(), true)].into();
    let no = [(rig.id.clone(), false)].into();
    for permission in [None, Some(&wrong), Some(&no), Some(&BTreeMap::new())] {
        family.permit(permission);
        assert_eq!(rig.open().err().unwrap().fault, Fault::NotAllowed);
    }
    assert_eq!(rig.board.lock().unwrap().opens, 0);
    assert!(rig.sent().is_empty());

    let dev = rig.take();
    rig.sent();
    rig.permit(false);
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    rig.permit(true);
    assert!(dev.set_mode(DeviceMode::Software, &limit()).unwrap_err().is_lost());
    assert!(dev.self_driving().unwrap().set_rules(&rules(&*dev), &limit()).unwrap_err().is_lost());
    assert!(rig.sent().is_empty());
}

#[test]
fn only_the_nine_known_models_have_cooling_and_ambiguous_ports_are_ignored() {
    let pids = [0x0c02, 0x0c03, 0x0c07, 0x0c08, 0x0c09, 0x0c0a, 0x0c12, 0x0c13, 0x0c15];
    let (meter, board) = rig(&[0x0c04, 0x0c14, 0x0c16, 0x0c2d, 0x0c09, 0x0c09, 0x1c00]);
    let family = AsetekCoolers::new(meter.usb);
    assert_eq!(family.products(), pids);
    assert!(family.find().unwrap().is_empty());
    assert_eq!(family.hand_back(Which::All, &limit()), Handback::NoCooler);
    assert_eq!(board.lock().unwrap().opens, 0);
    for pid in pids {
        let rig = Rig::new(pid);
        let found = rig.family.find().unwrap().remove(0);
        assert!(!found.is_tested);
        assert!(!found.name.contains("monitor"));
        assert_eq!(rig.board.lock().unwrap().opens, 0);
        let dev = rig.take();
        assert_eq!(dev.identity().name, found.name);
        assert_eq!(dev.identity().id, found.id);
        assert_eq!(dev.identity().firmware.as_deref(), Some("1.2.3.4"));
        assert!(!dev.identity().is_tested);
        assert!(dev.has_coolant());
        assert!(dev.clone().lights().is_none());
        let (fans, points, pump) = match pid {
            0x0c12 => (3, 7, 2),
            0x0c13 | 0x0c15 => (2, 7, 2),
            _ => (1, 6, 0x42),
        };
        assert_eq!(dev.channels().len(), fans + 1);
        assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(sample.coolant, Some(33.6));
        assert_eq!(sample.channels.len(), fans + 1);
        assert!(sample.broken.is_none());
        for (i, ch) in dev.channels().iter().enumerate() {
            assert_eq!(usize::from(ch.index), i);
            assert_eq!(ch.key, i.to_string());
            assert_eq!(ch.kind, if i == 0 { ChannelKind::Pump } else { ChannelKind::Fan });
            assert!(!ch.tells_duty);
            let read = sample.channels.iter().find(|c| c.index == ch.index).unwrap();
            assert_eq!(read.duty, None);
            assert_eq!(read.rpm, Some(if i == 0 { 2048 } else { 1099 + i as u16 }));
        }
        let abilities = dev.self_driving().unwrap().abilities();
        assert_eq!(abilities.most_points, points);
        assert_eq!(abilities.steps.len(), 1);
        let steps = &abilities.steps[&0];
        assert_eq!(steps.len(), if fans == 1 { 17 } else { 3 });
        assert_eq!((steps.first(), steps.last()), (Some(&50), Some(&100)));
        assert!(steps.is_sorted());
        let board = rig.board.lock().unwrap();
        assert_eq!(board.pump, pump);
        assert_eq!(board.curves.len(), fans);
        assert!(board.curves.values().all(|c| c[points..] == vec![100; points]));
    }
}

#[test]
fn pro_liquidctl_curve_and_balanced_pump_are_exact_and_mode_is_read_back() {
    let rig = Rig::new(0x0c12);
    let dev = rig.take();
    rig.sent();
    let mut wanted = rules(&*dev);
    wanted.insert(1, curve(&[(0.0, 10), (25.0, 50), (40.0, 100)]));
    wanted.insert(2, Fixed(40));
    wanted.insert(3, curve(&[(24.2, 20), (24.7, 25), (40.8, 60), (60.0, 100)]));
    dev.self_driving().unwrap().set_rules(&wanted, &limit()).unwrap();
    assert_eq!(
        rig.sent(),
        [
            vec![0x40, 0, 0, 25, 40, 60, 60, 60, 60, 10, 50, 100, 100, 100, 100, 100],
            vec![0x40, 1, 0, 59, 60, 60, 60, 60, 60, 40, 40, 100, 100, 100, 100, 100],
            vec![0x40, 2, 24, 40, 60, 60, 60, 60, 60, 25, 60, 100, 100, 100, 100, 100],
            vec![0x32, 1],
            vec![0x33],
        ]
    );
    rig.board.lock().unwrap().pump = 0;
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::NotAllowed);
    dev.set_mode(DeviceMode::Software, &limit()).unwrap();
    assert_eq!(rig.board.lock().unwrap().pump, 2);
}

#[test]
fn both_690_variants_use_one_six_point_curve_and_bounded_pump_codes() {
    for pid in [0x0c03, 0x0c08] {
        let rig = Rig::new(pid);
        let dev = rig.take();
        rig.sent();
        let mut wanted = rules(&*dev);
        wanted.insert(1, curve(&[(20.0, 25), (32.0, 39), (40.0, 50), (50.0, 75), (55.0, 90), (60.0, 100)]));
        dev.self_driving().unwrap().set_rules(&wanted, &limit()).unwrap();
        assert_eq!(rig.sent(), [vec![0x11, 0, 20, 32, 40, 50, 55, 60, 25, 39, 50, 75, 90, 100], vec![0x13, 0x3a]]);
    }
}

#[test]
fn all_seven_pro_points_fit_and_emergency_speed_raises_the_pump_first() {
    for (pid, pump, fans) in [(0x0c02, [0x13, 0x42], 1), (0x0c12, [0x32, 2], 3)] {
        let rig = Rig::new(pid);
        let dev = rig.take();
        let mut wanted = rules(&*dev);
        if fans == 3 {
            wanted.insert(3, curve(&[(10., 0), (20., 25), (29., 30), (33., 40), (35., 50), (50., 90), (55., 100)]));
        }
        dev.self_driving().unwrap().set_rules(&wanted, &limit()).unwrap();
        if fans == 3 {
            assert_eq!(rig.board.lock().unwrap().curves[&2], [10, 20, 29, 33, 35, 50, 55, 0, 25, 30, 40, 50, 90, 100]);
        }
        rig.sent();
        let full: Duties = (0..=fans).map(|i| (i, 100)).collect();
        assert_eq!(dev.set_duties(&full, &limit()).unwrap(), full);
        assert_eq!(rig.sent()[0], pump);
        let board = rig.board.lock().unwrap();
        assert!(board.curves.values().all(|c| c[c.len() / 2..].iter().all(|&p| p == 100)));
    }
}

#[test]
fn every_pump_request_rounds_up_and_a_valid_pump_curve_selects_maximum() {
    for (pid, base, top) in [(0x0c02, 0x32, 0x42), (0x0c13, 0, 2)] {
        let rig = Rig::new(pid);
        let dev = rig.take();
        let own = dev.self_driving().unwrap();
        let abilities = own.abilities();
        let steps = &abilities.steps[&0];
        let mut wanted = rules(&*dev);
        for p in 50..=100 {
            wanted.insert(0, Fixed(p));
            own.set_rules(&wanted, &limit()).unwrap();
            let code = rig.board.lock().unwrap().pump;
            assert!((base..=top).contains(&code));
            assert_eq!(usize::from(code - base), steps.iter().position(|&step| step >= p).unwrap());
        }
        wanted.insert(0, curve(&[(20.0, 50), (60.0, 100)]));
        own.set_rules(&wanted, &limit()).unwrap();
        assert_eq!(rig.board.lock().unwrap().pump, top);
    }
}

#[test]
fn invalid_rules_and_partial_or_fixed_duties_never_reach_the_wire() {
    for pid in [0x0c0a, 0x0c12] {
        let rig = Rig::new(pid);
        let dev = rig.take();
        let own = dev.self_driving().unwrap();
        let last = dev.channels().last().unwrap().index;
        let full: Duties = dev.channels().iter().map(|c| (c.index, 100)).collect();
        assert_eq!(dev.set_duties(&full, &limit()).unwrap(), full);
        rig.sent();
        for index in [0, last] {
            for p in 0..=255 {
                let mut bad = full.clone();
                bad.insert(index, p);
                if p != 100 {
                    assert_eq!(dev.set_duties(&bad, &limit()).unwrap_err().fault, Fault::NotAllowed);
                }
            }
            let mut missing = full.clone();
            missing.remove(&index);
            assert_eq!(dev.set_duties(&missing, &limit()).unwrap_err().fault, Fault::NotAllowed);
            let mut bad = rules(&*dev);
            bad.remove(&index);
            assert_eq!(own.set_rules(&bad, &limit()).unwrap_err().fault, Fault::NotAllowed);
            bad.insert(10, Fixed(100));
            assert_eq!(own.set_rules(&bad, &limit()).unwrap_err().fault, Fault::NotAllowed);
        }
        let too_many = (0..=own.abilities().most_points).map(|i| CurvePoint::new(i as f64, 100)).collect();
        for (index, rule) in [
            (0, Fixed(49)),
            (0, Fixed(101)),
            (0, curve(&[(20.0, 49), (60.0, 100)])),
            (0, curve(&[(20.0, 50), (61.0, 100)])),
            (last, Fixed(101)),
            (last, Curve(vec![])),
            (last, Curve(too_many)),
            (last, curve(&[(30.0, 100), (31.0, 101)])),
            (last, curve(&[(30.0, 80), (31.0, 50), (50.0, 100)])),
            (last, curve(&[(30.0, 80), (30.0, 100)])),
            (last, curve(&[(30.0, 80), (25.0, 100)])),
            (last, curve(&[(20.0, 10), (60.1, 100)])),
            (last, curve(&[(60.0, 99)])),
            (last, curve(&[(-0.1, 20), (50.0, 100)])),
            (last, curve(&[(f64::NAN, 20), (50.0, 100)])),
            (last, curve(&[(50.0, 100), (f64::INFINITY, 100)])),
        ] {
            let mut bad = rules(&*dev);
            bad.insert(index, rule);
            assert_eq!(own.set_rules(&bad, &limit()).unwrap_err().fault, Fault::NotAllowed);
        }
        assert!(rig.sent().is_empty());
    }
}

#[test]
fn taking_control_requires_consistent_status_before_the_first_write() {
    for (pid, at, byte, wrong) in [
        (0x0c12, 1, 1, 0),
        (0x0c12, 2, 4, 10),
        (0x0c12, 4, 3, 0),
        (0x0c12, 6, 3, 0xff),
        (0x0c12, 7, 3, 3),
        (0x0c03, 1, 14, 10),
        (0x0c03, 2, 10, 0),
        (0x0c09, 2, 23, 3),
        (0x0c0a, 2, 8, 0xff),
    ] {
        let rig = Rig::new(pid);
        rig.permit(true);
        rig.board.lock().unwrap().wrong = Some((at, byte, wrong));
        assert_eq!(rig.open().err().unwrap().fault, Fault::BadReply);
        let board = rig.board.lock().unwrap();
        assert_eq!(board.closes, 1);
        assert!(board.curves.is_empty());
        assert_eq!(board.pump, 0);
    }
}

#[test]
fn a_short_reply_at_any_point_in_setup_stops_without_a_second_handle_or_rollback() {
    for (pid, count) in [(0x0c09, 4), (0x0c12, 12)] {
        for at in 1..=count {
            let rig = Rig::new(pid);
            rig.permit(true);
            rig.board.lock().unwrap().short = Some(at);
            assert_eq!(rig.open().err().unwrap().fault, Fault::BadReply);
            assert_eq!(rig.family.hand_back_one(&rig.id, &limit()), Handback::Done { rescued: false });
            let board = rig.board.lock().unwrap();
            assert_eq!((board.opens, board.closes, board.sent.len()), (1, 1, at));
            assert!(board.curves.values().all(|c| c[c.len() / 2..].iter().all(|&p| p == 100)));
        }
    }
}

#[test]
fn h115i_pro_1040_status_capture_only_matches_that_model_firmware_and_header() {
    for (pid, wrong) in [(0x0c12, None), (0x0c15, None), (0x0c13, Some((1, 5, 5))), (0x0c13, Some((2, 1, 0x12)))] {
        let rig = Rig::new(pid);
        rig.permit(true);
        rig.board.lock().unwrap().h115i_capture = true;
        rig.board.lock().unwrap().wrong = wrong;
        assert_eq!(rig.open().err().unwrap().fault, Fault::BadReply);
        assert!(rig.board.lock().unwrap().curves.is_empty());
    }
    let rig = Rig::new(0x0c13);
    rig.board.lock().unwrap().h115i_capture = true;
    let dev = rig.take();
    assert_eq!(dev.identity().firmware.as_deref(), Some("1.0.4.0"));
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(sample.coolant, Some(33.1));
    assert!(sample.channels.iter().map(|ch| (ch.index, ch.rpm)).eq([(1, Some(149)), (2, Some(158)), (0, Some(1050))]));
    rig.board.lock().unwrap().h115i_capture = false;
    assert_eq!(dev.mode(&limit()).unwrap_err().fault, Fault::BadReply);
}

#[test]
fn partial_pro_samples_keep_the_hot_coolant_and_stop_at_the_failed_request() {
    let rig = Rig::new(0x0c15);
    let dev = rig.take();
    rig.sent();
    rig.board.lock().unwrap().wrong = Some((3, 3, 0));
    let sample = dev.read(&limit()).unwrap();
    assert_eq!(sample.coolant, Some(33.6));
    assert_eq!(sample.channels.len(), 1);
    assert_eq!(sample.broken.unwrap().fault, Fault::BadReply);
    assert!(dev.self_driving().unwrap().set_rules(&rules(&*dev), &limit()).unwrap_err().is_lost());
    assert_eq!(rig.sent(), [vec![0xa9], vec![0x41, 0], vec![0x41, 1]]);
}

#[test]
fn uncertain_writes_and_failed_pump_readback_abandon_the_profile() {
    for (pid, at, wrong) in [
        (0x0c12, 1, Some((0, 0x42))),
        (0x0c12, 2, None),
        (0x0c12, 3, Some((2, 0))),
        (0x0c12, 4, Some((0, 0x33))),
        (0x0c12, 5, Some((3, 0))),
        (0x0c09, 1, Some((23, 2))),
        (0x0c09, 2, None),
        (0x0c09, 2, Some((14, 10))),
    ] {
        let rig = Rig::new(pid);
        let dev = rig.take();
        let own = dev.self_driving().unwrap();
        rig.sent();
        if let Some((pos, bad)) = wrong {
            rig.board.lock().unwrap().wrong = Some((at, pos, bad));
        } else {
            rig.board.lock().unwrap().short = Some(at);
        }
        assert_eq!(own.set_rules(&rules(&*dev), &limit()).unwrap_err().fault, Fault::BadReply);
        assert_eq!(rig.sent().len(), at);
        assert!(dev.mode(&limit()).unwrap_err().is_lost());
        assert!(own.set_rules(&rules(&*dev), &limit()).unwrap_err().is_lost());
        assert!(dev.set_mode(DeviceMode::Software, &limit()).unwrap_err().is_lost());
        assert!(rig.sent().is_empty());
        assert!(!rig.family.is_concerned());
        assert_eq!(rig.board.lock().unwrap().opens, 1);
    }
}

#[test]
fn orderly_release_or_a_crash_leave_the_last_safe_profile_and_no_rescue_traffic() {
    for pid in [0x0c02, 0x0c13] {
        for orderly in [false, true] {
            let rig = Rig::new(pid);
            let dev = rig.take();
            let own = dev.self_driving().unwrap();
            own.set_rules(&rules(&*dev), &limit()).unwrap();
            let curves = rig.board.lock().unwrap().curves.clone();
            rig.sent();
            if orderly {
                dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
                assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
                assert_eq!(own.set_rules(&rules(&*dev), &limit()).unwrap_err().fault, Fault::NotAllowed);
                dev.close();
                assert!(dev.read(&limit()).unwrap_err().is_lost());
                assert!(dev.set_mode(DeviceMode::Software, &limit()).unwrap_err().is_lost());
            }
            drop(dev);
            let fresh = AsetekCoolers::new(rig.usb.clone());
            fresh.recover(&[rig.id.clone()].into());
            fresh.distrust();
            let since = Instant::now();
            for which in [Which::All, Which::Others, Which::Silent { since, patience: Duration::ZERO }, Which::Unheard { since }] {
                assert_eq!(fresh.hand_back(which, &limit()), Handback::Done { rescued: false });
            }
            assert_eq!(fresh.hand_back_one(&rig.id, &limit()), Handback::Done { rescued: false });
            assert!(!fresh.is_concerned());
            let board = rig.board.lock().unwrap();
            assert_eq!(board.curves, curves);
            assert!(board.sent.is_empty());
            assert_eq!((board.opens, board.closes), (1, 1));
        }
    }
}

#[test]
fn a_stop_after_one_curve_never_sends_the_remaining_packets() {
    for pid in [0x0c09, 0x0c12] {
        let rig = Rig::new(pid);
        let dev = rig.take();
        rig.sent();
        let stop = Stop::new();
        rig.board.lock().unwrap().stop = Some(stop.clone());
        let result = dev.self_driving().unwrap().set_rules(&rules(&*dev), &Limit::new(Duration::from_secs(1), &stop));
        assert_eq!(result.unwrap_err().fault, Fault::Stopped);
        assert_eq!(rig.sent().len(), 1);
        assert!(dev.mode(&limit()).unwrap_err().is_lost());
        assert_eq!(rig.family.hand_back(Which::All, &limit()), Handback::Done { rescued: false });
        assert!(rig.sent().is_empty());
    }
}

#[test]
fn a_blocked_write_excludes_other_calls_but_cannot_block_revocation_or_rescue() {
    let rig = Rig::new(0x0c12);
    let dev = rig.take();
    rig.sent();
    let (started, waiting) = mpsc::channel();
    let (resume, finish) = mpsc::channel();
    rig.board.lock().unwrap().pause = Some((started, finish));
    let writer = dev.clone();
    let job = thread::spawn(move || writer.self_driving().unwrap().set_rules(&rules(&*writer), &limit()));
    waiting.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(dev.read(&Limit::time_only(Duration::from_millis(5))).unwrap_err().fault, Fault::Timeout);
    rig.family.permit(None);
    assert_eq!(rig.family.hand_back(Which::All, &limit()), Handback::Done { rescued: false });
    resume.send(()).unwrap();
    assert!(job.join().unwrap().unwrap_err().is_lost());
    assert_eq!(rig.sent().len(), 1);
    assert_eq!(rig.board.lock().unwrap().opens, 1);
}
