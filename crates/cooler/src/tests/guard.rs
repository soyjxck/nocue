// SPDX-License-Identifier: GPL-3.0-or-later
use super::fake::*;
use nocue_core::{
    color::Rgb,
    device::{DeviceMode, Fault, Handback, Which},
    limit::{Limit, Stop},
};
use nocue_hid::SharedMutex;
use std::{
    sync::{Arc, atomic::AtomicBool, mpsc},
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(2);

fn busy(name: &str, work: impl FnOnce()) {
    let started = Stop::new();
    let release = Stop::new();
    let lock = SharedMutex::new(name);
    thread::scope(|scope| {
        scope.spawn(|| {
            let _guard = lock.acquire(WAIT, &limit(), &AtomicBool::new(false)).unwrap().unwrap();
            started.request();
            release.wait(WAIT);
        });
        assert!(started.wait(WAIT));
        work();
        release.request();
    });
}

#[test]
fn busy_mutex_spends_one_budget_across_all_endpoints_then_proceeds() {
    let rig = Rig::new();
    let dev = rig.connect();
    busy(&rig.name, || {
        let t = Instant::now();
        let sample = dev.read(&limit()).unwrap();
        assert!((Duration::from_millis(250)..Duration::from_millis(900)).contains(&t.elapsed()));
        assert_eq!(sample.coolant, Some(49.3));
        assert_eq!(sample.channels[0].rpm, Some(2610));
        assert_eq!(sample.channels[0].duty, Some(100));
    });
}

#[test]
fn rescue_bypasses_stuck_mutex_after_a_hundred_ms() {
    let rig = Rig::new();
    let _dev = rig.connect();
    busy(&rig.name, || {
        let t = Instant::now();
        assert_eq!(rig.hand_back(Which::All, Duration::from_millis(800)), Handback::Done { rescued: true });
        assert!((Duration::from_millis(70)..Duration::from_millis(700)).contains(&t.elapsed()));
        assert_eq!(rig.controller.mode(), 1);
    });
}

#[test]
fn busy_mutex_drops_lighting_without_sending_any_packet() {
    let rig = Rig::new();
    let lights = rig.connect().lights().unwrap();
    let wire = rig.hid.first();
    wire.clear();
    let frame = [Rgb::WHITE; 72];
    busy(&rig.name, || {
        let t = Instant::now();
        lights.show(&frame, &limit()).unwrap();
        assert!(t.elapsed() < Duration::from_millis(200));
        assert!(wire.sent().is_empty());
    });
    lights.show(&frame, &limit()).unwrap();
    assert_eq!(wire.commands(), [5, 13, 6, 7, 7, 7]);
}

#[test]
fn guard_is_owned_for_every_property_endpoint_command_and_lighting_packet() {
    let rig = Rig::new();
    let other = SharedMutex::new(&rig.name);
    let (check, rx) = mpsc::sync_channel::<()>(1);
    let (reply, result) = mpsc::sync_channel(1);
    let observer = thread::spawn(move || {
        while rx.recv().is_ok() {
            let available = other.acquire(Duration::ZERO, &limit(), &AtomicBool::new(false)).unwrap().is_some();
            reply.send(available).unwrap();
        }
    });
    let result = Arc::new(std::sync::Mutex::new(result));
    let response = result.clone();
    let send = check.clone();
    *rig.hid.filter.lock().unwrap() = Some(Arc::new(move |_, _, _| {
        send.send(()).unwrap();
        assert!(!response.lock().unwrap().recv_timeout(WAIT).unwrap());
    }));
    let dev = rig.connect();
    dev.mode(&limit()).unwrap();
    dev.read(&limit()).unwrap();
    dev.set_duties(&duties(100, 93), &limit()).unwrap();
    dev.clone().lights().unwrap().show(&[Rgb::WHITE; 72], &limit()).unwrap();
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    check.send(()).unwrap();
    assert!(result.lock().unwrap().recv_timeout(WAIT).unwrap());
    drop(dev);
    drop(rig);
    drop(check);
    observer.join().unwrap();
}

#[test]
fn abandoned_mutex_is_owned_and_released_on_this_thread() {
    let rig = Rig::new();
    let lights = rig.connect().lights().unwrap();
    let other = SharedMutex::new(&rig.name);
    thread::spawn(move || {
        let abandoned = other.acquire(WAIT, &limit(), &AtomicBool::new(false)).unwrap().unwrap();
        std::mem::forget(abandoned);
    })
    .join()
    .unwrap();
    let wire = rig.hid.first();
    wire.clear();
    lights.show(&[Rgb::WHITE; 72], &limit()).unwrap();
    assert_eq!(wire.commands(), [5, 13, 6, 7, 7, 7]);
    let observer = SharedMutex::new(&rig.name);
    assert!(thread::spawn(move || observer.acquire(Duration::ZERO, &limit(), &AtomicBool::new(false)).unwrap().is_some()).join().unwrap());
}

#[test]
fn waiting_for_the_global_mutex_honours_stop_and_close() {
    let rig = Rig::new();
    let dev = rig.connect();
    let wire = rig.hid.first();
    wire.clear();
    busy(&rig.name, || {
        let stop = Stop::new();
        let l = Limit::new(WAIT, &stop);
        thread::scope(|scope| {
            let rx = scope.spawn(|| dev.mode(&l));
            thread::sleep(Duration::from_millis(25));
            stop.request();
            assert_eq!(rx.join().unwrap().unwrap_err().fault, Fault::Stopped);
            let rx = scope.spawn(|| dev.mode(&limit()));
            thread::sleep(Duration::from_millis(25));
            dev.close();
            assert!(rx.join().unwrap().unwrap_err().is_lost());
        });
        assert!(wire.sent().is_empty());
    });
}
