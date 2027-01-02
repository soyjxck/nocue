// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

use super::fake::*;
use crate::bus::PAUSE;
use nocue_core::{
    color::Rgb,
    device::{CoolerRescue, DeviceMode, Family, Fault, Handback, Which},
    hid::HidSystem,
    limit::{Limit, Stop},
    option::Options,
};

fn no_rescue(rig: &Rig, writes: usize) {
    rig.family.distrust();
    assert_eq!(rig.family.hand_back(Which::All, &limit()), Handback::Done { rescued: false });
    assert_eq!(rig.opens(), 1);
    assert_eq!(rig.sends().len(), writes);
    assert!(!rig.device.open.load(Ordering::Acquire));
}

#[test]
fn even_a_late_or_duplicate_reply_ends_the_connection_without_a_retry_or_rescue() {
    for cause in 0..9 {
        let rig = Rig::new(0x0c18);
        rig.device.intercept(move |fake, _, r| match cause {
            0 => r.clear(),
            1 => r.truncate(64),
            2 => r[0] = 1,
            3 => r[1] = 0xfe,
            4 => {
                r[2] ^= 16;
                seal(r);
            }
            5 => r[64] ^= 1,
            6 => fake.queue(r.clone()),
            7 => thread::sleep(Duration::from_millis(125)),
            _ => r.truncate(1),
        });
        let error = rig.open().err().unwrap();
        assert_eq!(error.fault, if matches!(cause, 0 | 7) { Fault::Timeout } else { Fault::BadReply });
        assert!(!error.message.contains("private"));
        assert_eq!(rig.commands(), [(0, 255)]);
        no_rescue(&rig, 1);
    }
}

#[test]
fn a_panic_during_the_first_update_cannot_leave_a_reusable_sequence() {
    let rig = Rig::new(0x0c37);
    rig.device.intercept(|_, packet, _| {
        if packet[1] & 7 == 3 {
            panic!("interrupted write");
        }
    });
    // Custody catches the panic, but only the driver knows that the running
    // number is now uncertain and that a pause is required.
    assert_eq!(rig.open().err().unwrap().fault, Fault::ConnectionLost);
    assert_eq!(rig.open().err().unwrap().fault, Fault::Timeout);
    no_rescue(&rig, 2);
}

#[test]
fn reading_another_programs_packet_stops_any_further_writes() {
    for initial in [true, false] {
        let rig = Rig::new(0x0c22);
        let mut foreign = vec![0; 65];
        foreign[1] = 0xff;
        foreign[2] = 8;
        seal(&mut foreign);
        if initial {
            rig.device.queue(foreign);
            assert_eq!(rig.open().err().unwrap().fault, Fault::BadReply);
            no_rescue(&rig, 0);
        } else {
            let dev = rig.open().unwrap();
            rig.device.queue(foreign);
            assert_eq!(dev.self_driving().unwrap().set_rules(&rules(3), &limit()).unwrap_err().fault, Fault::BadReply);
            assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::ConnectionLost);
            no_rescue(&rig, 4);
        }
    }
}

#[test]
fn a_missing_reply_for_fan_three_requires_a_pause_and_a_fresh_connection() {
    let rig = Rig::new(0x0c22);
    let dev = rig.open().unwrap();
    rig.clear();
    rig.device.intercept(|_, _, r| r.clear());
    assert_eq!(dev.self_driving().unwrap().set_rules(&rules(3), &limit()).unwrap_err().fault, Fault::Timeout);
    assert_eq!(rig.commands(), [(3, 20)]);
    assert_eq!(dev.mode(&limit()).unwrap_err().fault, Fault::ConnectionLost);
    assert!(dev.set_mode(DeviceMode::Onboard, &limit()).is_err());
    assert!(dev.set_duties(&duties(3, 100), &limit()).is_err());
    // The failed exchange closed the wire. Custody still belongs to this device until close.
    assert_eq!(rig.open().err().unwrap().fault, Fault::NotAllowed);
    dev.close();
    assert_eq!(rig.open().err().unwrap().fault, Fault::Timeout);
    no_rescue(&rig, 1);
    // Each half individually contains only autonomous, safe settings.
    {
        let state = rig.device.state.lock().unwrap();
        assert_eq!(state.pump, 2);
        assert_eq!(state.fans, [2, 2, 0]);
    }
    thread::sleep(PAUSE + Duration::from_millis(10));
    rig.device.intercept(|_, _, _| {});
    rig.clear();
    let next = rig.open().unwrap();
    assert_eq!(rig.opens(), 2);
    assert_eq!(rig.commands(), [(0, 255), (3, 20), (0, 20), (0, 255)]);
    assert_eq!(rig.sends()[0][1], 8);
    dev.close();
    assert_eq!(next.mode(&limit()).unwrap(), DeviceMode::Software);
}

#[derive(Clone, Copy, PartialEq)]
enum During {
    Open,
    Rules,
    Read,
    Frame,
    Leave,
}

#[test]
fn stop_and_unplug_at_each_packet_including_setup_and_handback() {
    for (action, count) in [(During::Open, 5), (During::Rules, 2), (During::Read, 1), (During::Frame, 6), (During::Leave, 4)] {
        for n in 1..=count {
            for unplug in [false, true] {
                let rig = Rig::new(if matches!(action, During::Frame | During::Leave) { 0x0c19 } else { 0x0c37 });
                rig.permit();
                let device = (action != During::Open).then(|| rig.open().unwrap());
                let lights = device.clone().and_then(|d| d.lights());
                if action == During::Leave {
                    lights.as_ref().unwrap().show(&[Rgb::WHITE; 48], &limit()).unwrap();
                }
                rig.clear();
                let stop = Stop::new();
                let here = Limit::new(Duration::from_secs(5), &stop);
                rig.device.intercept(move |fake, _, reply| {
                    let sent = fake.state.lock().unwrap().sent.len();
                    if action == During::Open && sent == 4 {
                        // Also exercise a stop during the second calibration report.
                        reply[25] = 1;
                        seal(reply);
                    }
                    if sent == n {
                        if unplug {
                            fake.unplugged.store(true, Ordering::Release);
                        } else {
                            stop.request();
                        }
                    }
                });
                let dev = || device.as_ref().unwrap();
                let result = match action {
                    During::Open => rig.family.open(&rig.id, &Options::new(), &here).map(|_| ()),
                    During::Rules => dev().self_driving().unwrap().set_rules(&rules(3), &here),
                    During::Read => dev().read(&here).map(|_| ()),
                    During::Frame => lights.as_ref().unwrap().show(&[Rgb::BLACK; 48], &here),
                    During::Leave => dev().set_mode(DeviceMode::Onboard, &here),
                };
                assert_eq!(result.unwrap_err().fault, if unplug { Fault::ConnectionLost } else { Fault::Stopped });
                let mut writes = n;
                if let Some(device) = device {
                    let handback = device.set_mode(DeviceMode::Onboard, &here.cleanup(Duration::from_secs(2)));
                    if unplug {
                        assert_eq!(handback.unwrap_err().fault, Fault::ConnectionLost);
                    } else {
                        handback.unwrap();
                        if matches!(action, During::Frame | During::Leave) {
                            writes += 4;
                            assert!(rig.sends()[n..].iter().map(|p| p[1] & 7).eq([2, 3, 4, 1]));
                            assert!(!rig.device.state.lock().unwrap().lights);
                        }
                    }
                    device.close();
                }
                no_rescue(&rig, writes);
            }
        }
    }
}

#[test]
fn yielding_during_a_colour_packet_still_revokes_the_handle_even_for_cleanup() {
    let rig = Rig::new(0x0c18);
    let dev = rig.open().unwrap();
    let lights = dev.clone().lights().unwrap();
    let stop = Stop::new();
    let here = Limit::new(Duration::from_secs(2), &stop);
    rig.clear();
    rig.device.intercept(move |_, _, _| stop.yield_control());
    assert_eq!(lights.show(&[Rgb::WHITE; 24], &here).unwrap_err().fault, Fault::Stopped);
    assert!(dev.set_mode(DeviceMode::Onboard, &here.cleanup(Duration::from_secs(1))).is_err());
    assert_eq!(dev.mode(&limit()).unwrap_err().fault, Fault::ConnectionLost);
    no_rescue(&rig, 1);
}

#[test]
fn no_transmission_for_an_expired_deadline_a_stop_or_an_impossibly_short_update() {
    let rig = Rig::new(0x0c22);
    let dev = rig.open().unwrap();
    rig.clear();
    let stop = Stop::new();
    stop.request();
    for (bound, fault) in [(Limit::time_only(Duration::ZERO), Fault::Timeout), (Limit::new(Duration::from_secs(1), &stop), Fault::Stopped)]
    {
        assert_eq!(dev.mode(&bound).unwrap_err().fault, fault);
        assert_eq!(dev.read(&bound).unwrap_err().fault, fault);
        assert_eq!(dev.set_duties(&duties(3, 100), &bound).unwrap_err().fault, fault);
        assert_eq!(dev.set_mode(DeviceMode::Onboard, &bound).unwrap_err().fault, fault);
        assert_eq!(dev.clone().lights().unwrap().show(&[Rgb::BLACK; 16], &bound).unwrap_err().fault, fault);
    }
    assert_eq!(
        dev.self_driving().unwrap().set_rules(&rules(3), &Limit::time_only(Duration::from_millis(9))).unwrap_err().fault,
        Fault::Timeout
    );
    assert!(rig.sends().is_empty());
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
    dev.read(&limit()).unwrap();
}

#[test]
fn missing_and_stalled_sensors_never_turn_into_good_readings() {
    let rig = Rig::new(0x0c22);
    let dev = rig.open().unwrap();
    rig.device.intercept(|_, _, r| {
        r[9] = 255;
        r[16..18].fill(255);
        r[29..32].fill(0);
        r[44..46].fill(0);
        seal(r);
    });
    let status = dev.read(&limit()).unwrap();
    assert_eq!(status.coolant, None);
    assert_eq!(status.channels[0].rpm, Some(0));
    assert_eq!(status.channels[0].duty, Some(0));
    assert_eq!(status.channels[1].rpm, None);
    assert_eq!(status.channels[2].rpm, Some(1512));
    assert_eq!(status.channels[3].rpm, Some(0));
}

#[test]
fn a_changed_firmware_stops_control_even_with_a_valid_checksum() {
    for firmware in [[0x10, 32], [0x11, 16], [0, 0]] {
        let rig = Rig::new(0x0c19);
        let dev = rig.open().unwrap();
        rig.clear();
        rig.device.state.lock().unwrap().firmware = firmware;
        assert!(dev.read(&limit()).is_err());
        assert!(dev.set_duties(&duties(2, 100), &limit()).is_err());
        assert_eq!(rig.commands(), [(0, 255)]);
        no_rescue(&rig, 1);
    }
}

#[test]
fn the_fake_permanently_locks_on_bad_crc_wrong_number_short_interval_or_second_handle() {
    // Only this test bypasses the driver's guards, and only against System.
    for cause in 0..4 {
        let mut rig = Rig::new(0x0c20);
        rig.allow_lockup = true;
        let info = rig.hid.infos.lock().unwrap()[0].clone();
        let first = rig.hid.open(&info).unwrap();
        let mut report = [0; 65];
        report[1..4].copy_from_slice(&[0x3f, 8, 0xff]);
        seal(&mut report);
        match cause {
            0 => report[64] ^= 1,
            1 => {
                report[2] = 16;
                seal(&mut report);
            }
            2 => rig.device.state.lock().unwrap().last = Some(Instant::now()),
            _ => rig.hid.open(&info).unwrap().close(),
        }
        if cause < 3 {
            first.write(&report, &limit()).unwrap();
        }
        assert!(rig.device.locked.load(Ordering::Acquire));
        assert_eq!(first.read(&mut [0; 65], &limit()).unwrap_err().fault, Fault::Timeout);
        first.close();
        let again = rig.hid.open(&info).unwrap();
        assert_eq!(again.write(&report, &limit()).unwrap_err().fault, Fault::Timeout);
        again.close();
    }
}
