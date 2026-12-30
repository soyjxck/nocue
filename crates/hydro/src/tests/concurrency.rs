// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use super::fake::*;
use crate::with_mutex;
use nocue_core::{
    color::Rgb,
    device::{CoolerRescue, DeviceMode, Family, Fault},
    limit::Limit,
    option::Options,
};
use nocue_hid::SharedMutex;

#[test]
fn a_second_family_cannot_obtain_a_second_handle() {
    let rig = Rig::new(0x0c19);
    let dev = rig.open().unwrap();
    let other = with_mutex(rig.hid.clone(), &rig.guard);
    rig.hid.infos.lock().unwrap()[0].path.make_ascii_uppercase();
    let second_id = other.find().unwrap()[0].id.clone();
    assert_eq!(rig.id, second_id);
    other.permit(Some(&[(second_id.clone(), true)].into()));
    assert_eq!(other.open(&second_id, &Options::new(), &limit()).err().unwrap().fault, Fault::NotAllowed);
    assert_eq!(rig.open().err().unwrap().fault, Fault::NotAllowed);
    assert_eq!(rig.opens(), 1);
    dev.read(&limit()).unwrap();
    dev.close();
    let reopened = other.open(&second_id, &Options::new(), &limit()).unwrap().unwrap();
    assert_eq!(rig.opens(), 2);
    reopened.read(&limit()).unwrap();
}

#[test]
fn opening_waits_for_a_short_exchange_with_another_corsair_device() {
    let rig = Rig::new(0x0c22);
    let mutex = SharedMutex::new(&rig.guard);
    let held = mutex.acquire(Duration::from_millis(50), &limit(), &AtomicBool::new(false)).unwrap().unwrap();
    let (starting, started) = mpsc::sync_channel(0);
    thread::scope(|s| {
        let open = s.spawn(|| {
            starting.send(()).unwrap();
            rig.open().unwrap()
        });
        started.recv_timeout(Duration::from_secs(3)).unwrap();
        thread::sleep(Duration::from_millis(20));
        assert_eq!(rig.opens(), 0);
        drop(held);
        let dev = open.join().unwrap();
        assert_eq!(rig.opens(), 1);
        assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
    });
}

#[test]
fn another_program_using_the_mutex_also_blocks_opening_a_handle() {
    let rig = Rig::new(0x0c22);
    let mutex = SharedMutex::new(&rig.guard);
    let held = mutex.acquire(Duration::from_millis(50), &limit(), &AtomicBool::new(false)).unwrap().unwrap();
    thread::scope(|s| {
        s.spawn(|| {
            let start = Instant::now();
            assert_eq!(rig.open().err().unwrap().fault, Fault::Timeout);
            assert!(start.elapsed() >= Duration::from_millis(95));
        });
    });
    assert_eq!(rig.opens(), 0);
    drop(held);
    let dev = rig.open().unwrap();
    assert_eq!(rig.opens(), 1);
    dev.close();
}

#[test]
fn while_somebody_else_holds_the_windows_mutex_frames_drop_and_cooling_times_out() {
    let rig = Rig::new(0x0c20);
    let dev = rig.open().unwrap();
    let lights = dev.clone().lights().unwrap();
    rig.clear();
    let mutex = SharedMutex::new(&rig.guard);
    let held = mutex.acquire(Duration::from_millis(50), &limit(), &AtomicBool::new(false)).unwrap().unwrap();
    thread::scope(|s| {
        s.spawn(|| {
            lights.show(&[Rgb::BLACK; 16], &limit()).unwrap();
            let error = dev.read(&Limit::time_only(Duration::from_millis(40))).unwrap_err();
            assert_eq!(error.fault, Fault::Timeout);
        });
    });
    assert!(rig.sends().is_empty());
    drop(held);
    dev.read(&limit()).unwrap();
    assert_eq!(rig.sends()[0][1], 4 << 3);
}

fn pause_on_next_write(rig: &Rig) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (signal, entered) = mpsc::channel();
    let (resume, go) = mpsc::channel();
    let go = Mutex::new(go);
    let first = AtomicBool::new(true);
    rig.device.intercept(move |_, _, _| {
        if first.swap(false, Ordering::AcqRel) {
            signal.send(()).unwrap();
            go.lock().unwrap().recv_timeout(Duration::from_secs(3)).unwrap();
        }
    });
    (entered, resume)
}

#[test]
fn closing_during_a_write_keeps_the_reservation_until_the_writer_returns() {
    let rig = Rig::new(0x0c20);
    let dev = rig.open().unwrap();
    rig.clear();
    let (entered, resume) = pause_on_next_write(&rig);
    thread::scope(|s| {
        let work = s.spawn(|| dev.read(&limit()));
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        dev.close();
        assert!(!rig.device.open.load(Ordering::Acquire));
        assert_eq!(rig.open().err().unwrap().fault, Fault::NotAllowed);
        assert_eq!(rig.opens(), 1);
        resume.send(()).unwrap();
        assert_eq!(work.join().unwrap().unwrap_err().fault, Fault::ConnectionLost);
    });
    assert_eq!(rig.commands(), [(0, 255)]);
}

#[test]
fn the_windows_mutex_and_both_fan_packets_take_precedence_over_lighting() {
    let rig = Rig::new(0x0c37);
    let dev = rig.open().unwrap();
    let lights = dev.clone().lights().unwrap();
    rig.clear();
    let (entered, resume) = pause_on_next_write(&rig);
    let mutex = SharedMutex::new(&rig.guard);
    thread::scope(|s| {
        let work = s.spawn(|| dev.self_driving().unwrap().set_rules(&rules(3), &limit()));
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        lights.show(&[Rgb::WHITE; 16], &limit()).unwrap();
        assert!(mutex.acquire(Duration::ZERO, &limit(), &AtomicBool::new(false)).unwrap().is_none());
        assert_eq!(rig.commands(), [(3, 20)]);
        resume.send(()).unwrap();
        work.join().unwrap().unwrap();
    });
    assert_eq!(rig.commands(), [(3, 20), (0, 20)]);
    lights.show(&[Rgb::BLACK; 16], &limit()).unwrap();
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
}

#[test]
fn simultaneous_read_write_and_show_never_interleave_the_split_updates() {
    let rig = Rig::new(0x0c22);
    let dev = rig.open().unwrap();
    let lights = dev.clone().lights().unwrap();
    rig.clear();
    thread::scope(|s| {
        s.spawn(|| {
            for _ in 0..6 {
                dev.self_driving().unwrap().set_rules(&rules(3), &limit()).unwrap();
            }
        });
        s.spawn(|| {
            for _ in 0..12 {
                dev.read(&limit()).unwrap();
            }
        });
        for _ in 0..12 {
            lights.show(&[Rgb::WHITE; 16], &limit()).unwrap();
        }
    });
    let commands = rig.commands();
    assert_eq!(commands.iter().filter(|&&p| p == (0, 255)).count(), 12);
    assert_eq!(commands.windows(2).filter(|pair| pair == &[(3, 20), (0, 20)]).count(), 6);
    assert_eq!(rig.opens(), 1);
}
