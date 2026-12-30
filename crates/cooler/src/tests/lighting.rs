// SPDX-License-Identifier: GPL-3.0-or-later
use super::fake::*;
use nocue_core::{
    color::Rgb,
    device::{DeviceMode, Fault},
    limit::Stop,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn frame() -> Vec<Rgb> {
    (0..72).map(|n| Rgb::new(n * 3 + 1, n * 3 + 2, n * 3 + 3)).collect()
}
const WAIT: Duration = Duration::from_secs(10);

fn exact_frame(pid: u16, size: usize, parts: &[usize]) {
    let rig = Rig::pid(pid);
    let light = rig.connect().lights().unwrap();
    let wire = rig.hid.first();
    wire.clear();
    light.show(&frame(), &limit()).unwrap();
    let sent = wire.sent();
    assert_eq!(sent.len(), parts.len() + 2);
    let mut close = hex("0008050100");
    close.resize(size, 0);
    assert_eq!(sent[0], close);
    let mut open = hex("00080D0022");
    open.resize(size, 0);
    assert_eq!(sent[1], open);
    let mut next = 1;
    for (i, &length) in parts.iter().enumerate() {
        let mut expected = hex(if i == 0 { "00080600DA0000001200" } else { "00080700" });
        for _ in 0..length {
            expected.push(next);
            next += 1;
        }
        expected.resize(size, 0);
        assert_eq!(sent[i + 2], expected);
    }
    assert_eq!(next, 217);
    assert!(wire.writes.lock().unwrap().iter().all(|&ep| ep == 0x22));
}

#[test]
fn seventy_two_led_frame_every_byte() {
    exact_frame(0x0c32, 65, &[55, 61, 61, 39]);
}
#[test]
fn seventy_two_led_frame_every_byte_long_payload() {
    exact_frame(0x0c1c, 97, &[87, 93, 36]);
}

#[test]
fn colour_handle_survives_cooling_and_reopens_after_mode_change() {
    let rig = Rig::new();
    let dev = rig.connect();
    let lights = dev.clone().lights().unwrap();
    let wire = rig.hid.first();
    assert_eq!(lights.max_fps(), 30);
    assert_eq!(lights.show(&[Rgb::BLACK; 71], &limit()).unwrap_err().fault, Fault::NotAllowed);
    lights.show(&frame(), &limit()).unwrap();
    dev.set_duties(&duties(100, 93), &limit()).unwrap();
    dev.read(&limit()).unwrap();
    thread::sleep(Duration::from_millis(45));
    wire.clear();
    lights.show(&frame(), &limit()).unwrap();
    assert_eq!(wire.commands(), [6, 7, 7, 7]);
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    thread::sleep(Duration::from_millis(45));
    wire.clear();
    lights.show(&frame(), &limit()).unwrap();
    assert!(wire.sent().is_empty());
    dev.set_mode(DeviceMode::Software, &limit()).unwrap();
    wire.clear();
    lights.show(&frame(), &limit()).unwrap();
    assert_eq!(wire.commands(), [5, 13, 6, 7, 7, 7]);
}

#[test]
fn interrupted_frame_is_not_replayed_and_next_frame_starts_clean() {
    let rig = Rig::new();
    let light = rig.connect().lights().unwrap();
    let wire = rig.hid.first();
    wire.clear();
    wire.intercept(|_, q, r| {
        if q[2] == 7 {
            r.clear();
        }
    });
    assert_eq!(light.show(&frame(), &limit()).unwrap_err().fault, Fault::Timeout);
    assert_eq!(wire.commands(), [5, 13, 6, 7]);
    *wire.filter.lock().unwrap() = None;
    thread::sleep(Duration::from_millis(45));
    wire.clear();
    light.show(&frame(), &limit()).unwrap();
    assert_eq!(wire.commands(), [5, 13, 6, 7, 7, 7]);
}

#[test]
fn busy_cooling_drops_lighting() {
    let rig = Rig::new();
    let dev = rig.connect();
    let lights = dev.clone().lights().unwrap();
    let wire = rig.hid.first();
    wire.clear();
    let started = Stop::new();
    let resume = Stop::new();
    let (ready, wake) = (started.clone(), resume.clone());
    wire.intercept(move |_, _, _| {
        ready.request();
        wake.wait(WAIT);
    });
    let read = thread::spawn(move || dev.mode(&limit()));
    assert!(started.wait(WAIT));
    let start = Instant::now();
    lights.show(&frame(), &limit()).unwrap();
    let elapsed = start.elapsed();
    resume.request();
    assert_eq!(read.join().unwrap().unwrap(), DeviceMode::Software);
    assert_eq!(wire.commands(), [2]);
    assert!(elapsed < Duration::from_millis(250));
}

#[test]
fn waiting_cooling_gets_the_next_packet_during_continuous_lighting() {
    let rig = Rig::new();
    let dev = rig.connect();
    let lights = dev.clone().lights().unwrap();
    let wire = rig.hid.first();
    wire.clear();
    let started = Stop::new();
    let resume = Stop::new();
    let again = Stop::new();
    let (ready, wake, second) = (started.clone(), resume.clone(), again.clone());
    let count = AtomicUsize::new(0);
    wire.intercept(move |_, q, _| {
        if q[2] == 6 && q[3] == 0 {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                ready.request();
                wake.wait(WAIT);
            } else {
                second.request();
            }
        }
    });
    let rendering = thread::spawn(move || {
        let t = Instant::now();
        while !again.is_requested() && t.elapsed() < WAIT {
            lights.show(&frame(), &limit()).unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        assert!(again.is_requested());
    });
    assert!(started.wait(WAIT));
    let unblocking = thread::spawn(move || {
        thread::sleep(Duration::from_millis(5));
        resume.request();
    });
    dev.set_duties(&duties(100, 93), &limit()).unwrap();
    unblocking.join().unwrap();
    rendering.join().unwrap();
    assert!(wire.commands().starts_with(&[5, 13, 6, 5, 13, 6, 5]));
    assert_eq!(wire.sent()[3][5], 0x18);
}

#[test]
fn burst_is_rate_limited() {
    let rig = Rig::new();
    let light = rig.connect().lights().unwrap();
    let wire = rig.hid.first();
    wire.clear();
    let t = Instant::now();
    for _ in 0..100 {
        light.show(&frame(), &limit()).unwrap();
    }
    let starts = wire.commands().iter().filter(|&&c| c == 6).count();
    assert!((1..=1 + (t.elapsed().as_secs_f64() * 40.0) as usize).contains(&starts));
}

#[test]
fn scheduler_jitter_does_not_drop_every_other_frame() {
    let rig = Rig::new();
    let light = rig.connect().lights().unwrap();
    let wire = rig.hid.first();
    wire.clear();
    for _ in 0..12 {
        light.show(&frame(), &limit()).unwrap();
        thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(wire.commands().iter().filter(|&&c| c == 6).count(), 12);
}

#[test]
fn writes_only_volatile_duty_and_colour_never_ports_or_onboard_curves() {
    let rig = Rig::new();
    let dev = rig.connect();
    dev.set_duties(&duties(100, 93), &limit()).unwrap();
    dev.read(&limit()).unwrap();
    dev.clone().lights().unwrap().show(&frame(), &limit()).unwrap();
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    let wire = rig.hid.first();
    assert_eq!(wire.writes.lock().unwrap().as_slice(), [0x18, 0x18, 0x22, 0x22, 0x22, 0x22]);
    assert!(wire.sent().iter().all(|q| q[2] != 0x0d || !matches!(q[4], 0x1e | 0x60..=0x62)));
}

#[test]
fn lights_and_cooling_share_the_same_handle_and_close_state() {
    let rig = Rig::new();
    let dev = rig.connect();
    let lights = Arc::clone(&dev).lights().unwrap();
    dev.close();
    assert!(lights.show(&frame(), &limit()).unwrap_err().is_lost());
    assert!(dev.set_mode(DeviceMode::Software, &limit()).unwrap_err().is_lost());
    assert!(dev.mode(&limit()).unwrap_err().is_lost());
    assert!(dev.read(&limit()).unwrap_err().is_lost());
    assert!(dev.set_duties(&duties(100, 50), &limit()).unwrap_err().is_lost());
    assert_eq!(rig.hid.opened().len(), 1);
}
