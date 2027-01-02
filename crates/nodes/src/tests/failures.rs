// SPDX-License-Identifier: GPL-3.0-or-later
use super::fake::*;
use nocue_core::{
    color::Rgb,
    device::{CoolerRescue, DeviceMode, Family, Fault, Handback, Which},
    limit::{Limit, Stop},
    option::{OptionValue, Options},
};
use std::{
    sync::{Arc, Mutex, atomic::Ordering, mpsc},
    thread,
    time::{Duration, Instant},
};

#[test]
fn rescue_never_writes_to_an_unrecognised_report_layout() {
    for (input, output) in [(0, 0), (16, 65), (17, 63), (18, 65), (17, usize::MAX)] {
        let rig = Rig::new(0x0c10);
        rig.permit();
        let mut infos = rig.hid.infos.lock().unwrap();
        infos[0].input_len = input;
        infos[0].output_len = output;
        drop(infos);
        assert!(rig.commanders.open("commander-pro:abc", &Options::new(), &limit()).is_err());
        assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Failed);
        assert!(rig.hid.handles.lock().unwrap().iter().all(|h| h.sent().is_empty() && h.closed.load(Ordering::Acquire)));
    }
}

#[test]
fn invalid_firmware_or_fan_map_cannot_establish_control() {
    for case in 0..12 {
        let rig = Rig::new(0x0c10);
        rig.permit();
        *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |h, q, r| match (case, q[0]) {
            (0, 2) => r.fill(0),
            (1, 2) => r[2..5].fill(0xff),
            (2, 2) => r[0] = 1,
            (3, 2) => r.truncate(4),
            (4, 2) => r.clear(),
            (5, 0x20) => r[2] = 3,
            (6, 0x20) => r[1] = 0x10,
            (7, 0x20) => h.queue(r.clone()),
            (8, 0x20) => r[8] = 1,
            (9, 0x22) if q[1] == 2 => r[1] = 0x12,
            (10, 0x22) if q[1] == 0 => r[1] = 0x10,
            (11, 0x22) if q[1] == 0 => {
                r[1] = 0;
                r[2] = 99;
            }
            _ => (),
        }));
        let err = rig.commanders.open("commander-pro:abc", &Options::new(), &limit()).err().unwrap();
        assert_eq!(err.fault, if case == 4 { Fault::Timeout } else { Fault::BadReply });
        // Custody attempts a handback on the same connection even after a failed setup.
        assert_eq!(rig.hid.handles.lock().unwrap().len(), 1);
        let sent = rig.first().sent();
        // A malformed map or duty can interrupt verification, but only after all six writes.
        let rescue = rescue_requests();
        assert!(sent.windows(7).any(|packets| packets == &rescue[..7]));
        assert!(rig.first().closed.load(Ordering::Acquire));
        assert_eq!(rig.held(), [100; 6]);
    }
}

#[test]
fn interrupted_open_always_leaves_a_way_to_rescue() {
    for unplug in [false, true] {
        for after in 1..=8 {
            let rig = Rig::new(0x0c10);
            rig.permit();
            let stop = Stop::new();
            let end = Limit::new(Duration::from_secs(3), &stop);
            *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |h, _, _| {
                if h.sent().len() == after {
                    if unplug {
                        h.unplugged.store(true, Ordering::Release);
                    } else {
                        stop.request();
                    }
                }
            }));
            let error = rig.commanders.open("commander-pro:abc", &Options::new(), &end).err().unwrap();
            assert_eq!(error.fault, if unplug { Fault::ConnectionLost } else { Fault::Stopped });
            assert!(rig.first().closed.load(Ordering::Acquire));
            if unplug {
                assert_eq!(rig.first().sent().len(), after);
                *rig.hid.filter.lock().unwrap() = None;
                assert_eq!(rig.commanders.hand_back_one("commander-pro:abc", &limit()), Handback::Done { rescued: true });
            } else {
                assert_eq!(&rig.first().sent()[after..], rescue_requests());
            }
            assert_eq!(rig.held(), [100; 6]);
        }
    }
}

#[test]
fn wrong_payloads_and_failed_sensors_are_absent_and_never_migrate() {
    let rig = Rig::new(0x0c10);
    let dev = rig.cooler(&Options::new());
    rig.first().queue(vec![0; 17]);
    rig.first().intercept(|h, q, r| match (q[0], q[1]) {
        (0x11, 0) => r[1] = 0x11,
        (0x11, 3) => r[2] = 0x7f,
        (0x21, 0) => r[2..4].fill(0xff),
        (0x21, 1) => h.queue(vec![0; 17]),
        (0x22, _) => r[2] = 101,
        (0x12, 0) => r.truncate(3),
        (0x12, 1) => r[2..4].copy_from_slice(&12066_u16.to_be_bytes()),
        _ => (),
    });
    let read = dev.read(&limit()).unwrap();
    assert_eq!(read.probe, None);
    assert!(read.others.iter().map(|s| s.id.as_str()).eq(["probe2", "3v3"]));
    assert!(read.channels.iter().map(|c| c.rpm).eq([None, None, Some(987)]));
    assert!(read.channels.iter().all(|c| c.duty.is_none()));
    assert!(read.broken.is_none());
    rig.first().clear();
    rig.first().intercept(|_, q, r| {
        if q[0] == 0x10 {
            r[4] = 2;
        }
    });
    let read = dev.read(&limit()).unwrap();
    assert_eq!(read.probe, None);
    assert!(!rig.first().commands().contains(&0x11));
    rig.first().intercept(|_, _, r| r.clear());
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::Timeout);
}

#[test]
fn losing_the_fan_map_invalidates_the_connection() {
    let rig = Rig::new(0x0c10);
    let dev = rig.cooler(&Options::new());
    rig.first().clear();
    *rig.hid.controller.fans.lock().unwrap() = [1, 2, 2, 0, 1, 0];
    let read = dev.read(&limit()).unwrap();
    assert!(read.broken.unwrap().is_lost());
    assert_eq!(read.probe, Some(26.91));
    assert!(read.channels.iter().all(|c| c.rpm.is_none() && c.duty.is_none()));
    assert_eq!(rig.first().commands().last(), Some(&0x20));
    assert!(dev.mode(&limit()).unwrap_err().is_lost());
    assert!(dev.set_duties(&duties(60), &limit()).unwrap_err().is_lost());
    assert_eq!(rig.first().commands().last(), Some(&0x20));
}

#[test]
fn unplug_or_stop_mid_sample_retains_only_prior_values() {
    for unplug in [false, true] {
        for after in 1..=12 {
            let rig = Rig::new(0x0c10);
            let dev = rig.cooler(&Options::new());
            rig.first().clear();
            let stop = Stop::new();
            let end = Limit::new(Duration::from_secs(3), &stop);
            rig.first().intercept(move |h, _, _| {
                if h.sent().len() == after {
                    if unplug {
                        h.unplugged.store(true, Ordering::Release);
                    } else {
                        stop.request();
                    }
                }
            });
            let error = match dev.read(&end) {
                Ok(read) => {
                    assert!(after > 1);
                    assert_eq!(read.probe, (after > 2).then_some(26.91));
                    read.broken.unwrap()
                }
                Err(error) => {
                    assert_eq!(after, 1);
                    error
                }
            };
            assert_eq!(error.fault, if unplug { Fault::ConnectionLost } else { Fault::Stopped });
            assert_eq!(rig.first().sent().len(), after);
        }
    }
}

#[test]
fn failure_halfway_through_a_duty_list_restores_all_the_connected_outputs() {
    for fail in 0..3 {
        for case in 0..4 {
            let rig = Rig::new(0x0c10);
            let dev = rig.cooler(&Options::new());
            rig.first().clear();
            rig.first().intercept(move |h, q, r| {
                if q[..3] == [0x23, fail, 55] {
                    match case {
                        0 => r.clear(),
                        1 => r[1] = 0x12,
                        2 => r[2] = 55,
                        _ => h.queue(vec![0; 17]),
                    }
                }
            });
            let error = dev.set_duties(&duties(55), &limit()).unwrap_err();
            assert_eq!(error.fault, if case == 0 { Fault::Timeout } else { Fault::BadReply });
            assert_eq!(&rig.held()[..3], &[100; 3]);
            assert_eq!(&rig.first().sent()[usize::from(fail) + 1..], &[vec![0x23, 0, 100], vec![0x23, 1, 100], vec![0x23, 2, 100]]);
        }
    }
}

#[test]
fn stop_or_loss_during_a_write_does_not_use_the_interrupted_connection_again() {
    for unplug in [false, true] {
        for after in 1..=3 {
            let rig = Rig::new(0x0c10);
            let dev = rig.cooler(&Options::new());
            rig.first().clear();
            let stop = Stop::new();
            let end = Limit::new(Duration::from_secs(3), &stop);
            rig.first().intercept(move |h, _, _| {
                if h.sent().len() == after {
                    if unplug {
                        h.unplugged.store(true, Ordering::Release);
                    } else {
                        stop.request();
                    }
                }
            });
            let error = dev.set_duties(&duties(55), &end).unwrap_err();
            assert_eq!(error.fault, if unplug { Fault::ConnectionLost } else { Fault::Stopped });
            assert_eq!(rig.first().sent().len(), after);
            dev.close();
            assert_eq!(rig.commanders.hand_back_one("commander-pro:abc", &limit()), Handback::Done { rescued: true });
            assert_eq!(rig.held(), [100; 6]);
        }
    }
}

#[test]
fn a_new_fan_during_shutdown_cannot_be_marked_safe_without_a_write() {
    let rig = Rig::new(0x0c10);
    let dev = rig.cooler(&Options::new());
    rig.hid.controller.fans.lock().unwrap()[5] = 2;
    assert!(dev.set_mode(DeviceMode::Onboard, &limit()).unwrap_err().is_lost());
    assert!(rig.commanders.is_concerned());
    assert_eq!(rig.commanders.hand_back(Which::Others, &limit()), Handback::Done { rescued: true });
    assert_eq!(rig.held(), [100; 6]);
}

#[test]
fn a_failed_pwm_confirmation_does_not_certify_onboard_mode() {
    let rig = Rig::new(0x0c10);
    let dev = rig.cooler(&[("exitDuty".into(), OptionValue::Number(60))].into());
    rig.first().intercept(|_, q, r| {
        if q[0] == 0x22 {
            r[2] = 55;
        }
    });
    assert_eq!(dev.set_mode(DeviceMode::Onboard, &limit()).unwrap_err().fault, Fault::BadReply);
    assert_eq!(dev.mode(&limit()).unwrap_err().fault, Fault::BadReply);
    assert_eq!(dev.set_duties(&duties(55), &limit()).unwrap_err().fault, Fault::NotAllowed);
    assert!(rig.commanders.is_concerned());
    assert_eq!(rig.commanders.hand_back(Which::Others, &limit()), Handback::Done { rescued: true });
    assert_eq!(rig.held(), [100; 6]);
}

#[test]
fn a_rescue_acknowledged_but_still_at_quarter_speed_is_retried() {
    for kind in [1, 2] {
        for port in 0_u8..6 {
            let rig = Rig::new(0x0c10);
            rig.permit();
            let controller = rig.hid.controller.clone();
            let index = usize::from(port);
            controller.fans.lock().unwrap()[index] = kind;
            controller.duties.lock().unwrap()[index] = 25;
            *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |_, q, r| {
                if q[..3] == [0x23, port, 100] {
                    // A bare ACK is indistinguishable from another writer's reply.
                    controller.duties.lock().unwrap()[index] = 25;
                }
                if kind == 1 && q[..2] == [0x22, port] {
                    // Some three-pin ports report their duty too.
                    r[1] = 0;
                    r[2] = controller.duties.lock().unwrap()[index];
                }
            }));
            assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Failed);
            assert_eq!(&rig.first().commands()[..6], &[0x23; 6]);
            assert_eq!(rig.held()[index], 25);
            *rig.hid.filter.lock().unwrap() = None;
            assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
            assert_eq!(rig.held(), [100; 6]);
        }
    }
}

#[test]
fn rescue_rechecks_an_empty_map_before_skipping_duty_queries() {
    for empty in [true, false] {
        let rig = Rig::new(0x0c10);
        rig.permit();
        if empty {
            *rig.hid.controller.fans.lock().unwrap() = [0; 6];
        }
        *rig.hid.filter.lock().unwrap() = Some(Arc::new(|h, q, r| {
            if q[0] == 0x20 && h.sent().len() == 7 {
                // A late write acknowledgement also looks like an empty map.
                r.fill(0);
            }
        }));
        assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
        let mut expected = rescue_requests();
        if empty {
            expected.truncate(7);
        }
        expected.splice(7..7, [vec![0x02], vec![0x20]]);
        assert_eq!(rig.first().sent(), expected);
    }
}

#[test]
fn rescue_does_not_treat_a_missing_or_refused_pwm_reading_as_a_three_pin_fan() {
    for missing in [true, false] {
        let rig = Rig::new(0x0c10);
        rig.permit();
        *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |_, q, r| {
            if q[..2] == [0x22, 2] {
                if missing {
                    r.clear();
                } else {
                    r[1] = 0x12;
                    r[2] = 0;
                }
            }
        }));
        assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Failed);
        assert_eq!(rig.held(), [100; 6]);
    }
}

#[test]
fn a_failed_rescue_still_attempts_the_other_ports_and_can_be_retried() {
    for failed in 0..6 {
        let rig = Rig::new(0x0c10);
        rig.permit();
        *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |_, q, r| {
            if q[..3] == [0x23, failed, 100] {
                r[1] = 0x12;
            }
        }));
        assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Failed);
        assert_eq!(rig.first().commands(), [0x23; 6]);
        assert!(rig.first().closed.load(Ordering::Acquire));
        *rig.hid.filter.lock().unwrap() = None;
        assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
        assert_eq!(rig.last().sent(), rescue_requests());
    }
}

#[test]
fn wait_for_three_good_foreign_replies_before_sparing_a_controller() {
    let rig = Rig::new(0x0c10);
    rig.permit();
    let since = Instant::now();
    let listen = Which::Silent { since, patience: Duration::from_secs(3) };
    assert_eq!(rig.commanders.hand_back(listen, &limit()), Handback::Listening);
    rig.first().queue(vec![0; 2]);
    rig.first().queue(vec![1; 17]);
    let mut refused = vec![0; 17];
    refused[1] = 0x11;
    rig.first().queue(refused);
    rig.first().queue(vec![0; 17]);
    rig.first().queue(vec![0; 17]);
    assert_eq!(rig.commanders.hand_back(listen, &limit()), Handback::Listening);
    rig.first().queue(vec![0; 17]);
    assert_eq!(rig.commanders.hand_back(listen, &limit()), Handback::Controlled);
    assert_eq!(rig.commanders.hand_back(Which::Unheard { since }, &limit()), Handback::Controlled);
    assert_eq!(rig.hid.handles.lock().unwrap().len(), 1);
    assert!(rig.first().sent().is_empty());
}

#[test]
fn a_silent_neighbour_can_finish_its_timeout_without_costing_a_cooling_pass() {
    let rig = Rig::new(0x0c10);
    let dev = rig.cooler(&Options::new());
    let mutex = nocue_hid::SharedMutex::new(&rig.name);
    let closed = std::sync::atomic::AtomicBool::new(false);
    let held = mutex.acquire(Duration::from_secs(1), &limit(), &closed).unwrap().unwrap();
    let (ready, started) = mpsc::sync_channel(0);
    thread::scope(|scope| {
        let work = scope.spawn(|| {
            ready.send(()).unwrap();
            assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
            assert_eq!(dev.set_duties(&duties(65), &limit()).unwrap(), duties(65));
        });
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        thread::sleep(Duration::from_millis(190));
        drop(held);
        work.join().unwrap();
    });
    assert_eq!(&rig.held()[..3], &[65; 3]);
}

#[test]
fn rescue_can_pass_a_stalled_writer_and_it_cannot_resume_afterwards() {
    let rig = Rig::new(0x0c10);
    let dev = rig.cooler(&options(1, "ll", 1));
    let lights = dev.clone().lights().unwrap();
    rig.first().clear();
    let (started, ready) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let wait = Mutex::new(wait);
    rig.first().intercept(move |_, q, _| {
        if q[..3] == [0x23, 0, 55] {
            started.send(()).unwrap();
            wait.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
        }
    });
    let writer = thread::spawn(move || dev.set_duties(&duties(55), &limit()));
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    lights.show(&[Rgb::WHITE; 16], &limit()).unwrap();
    assert_eq!(rig.commanders.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    resume.send(()).unwrap();
    assert!(writer.join().unwrap().unwrap_err().is_lost());
    assert_eq!(rig.first().sent(), [vec![0x23, 0, 55]]);
    assert_eq!(rig.last().sent(), rescue_requests());
    assert_eq!(rig.held(), [100; 6]);
    assert!(lights.show(&[Rgb::WHITE; 16], &limit()).unwrap_err().is_lost());
}
