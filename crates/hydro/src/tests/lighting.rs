// SPDX-License-Identifier: GPL-3.0-or-later
use super::fake::*;
use nocue_core::{
    color::Rgb,
    device::{DeviceMode, Fault},
    limit::Limit,
};
use std::{thread, time::Duration};

#[test]
fn a_slow_colour_reply_keeps_the_shared_cooling_connection() {
    let rig = Rig::new(0x0c18);
    let dev = rig.open().unwrap();
    let lights = dev.clone().lights().unwrap();
    rig.clear();
    rig.device.intercept(|_, packet, _| {
        if packet[1] & 7 == 4 {
            thread::sleep(Duration::from_millis(65));
        }
    });
    lights.show(&[Rgb::WHITE; 24], &Limit::time_only(Duration::from_millis(500))).unwrap();
    assert!(rig.sends().iter().map(|p| p[1] & 7).eq(1..=5));
    dev.self_driving().unwrap().set_rules(&rules(2), &limit()).unwrap();
    assert_eq!(dev.read(&limit()).unwrap().channels[0].duty, Some(67));
    assert_eq!(rig.opens(), 1);
}

#[test]
fn a_frame_without_time_for_a_reply_drops_before_the_first_write() {
    let rig = Rig::new(0x0c18);
    let dev = rig.open().unwrap();
    let lights = dev.clone().lights().unwrap();
    rig.clear();
    lights.show(&[Rgb::BLACK; 24], &Limit::time_only(Duration::from_millis(90))).unwrap();
    lights.release(&limit()).unwrap();
    assert!(rig.sends().is_empty());
    dev.read(&limit()).unwrap();
    lights.show(&[Rgb::BLACK; 24], &limit()).unwrap();
    assert_eq!(rig.opens(), 1);
}

#[test]
fn an_uncertain_colour_reply_still_ends_the_connection() {
    for missing in [true, false] {
        let rig = Rig::new(0x0c18);
        let dev = rig.open().unwrap();
        let lights = dev.clone().lights().unwrap();
        rig.clear();
        rig.device.intercept(move |_, packet, reply| {
            if packet[1] & 7 == 4 {
                if missing {
                    reply.clear();
                } else {
                    thread::sleep(Duration::from_millis(125));
                }
            }
        });
        assert_eq!(lights.show(&[Rgb::BLACK; 24], &limit()).unwrap_err().fault, Fault::Timeout);
        assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::ConnectionLost);
        assert!(rig.sends().iter().map(|p| p[1] & 7).eq(1..=4));
        assert_eq!(rig.opens(), 1);
    }
}

#[test]
fn complete_bgr_frames_span_one_two_or_three_packets_after_setup() {
    for (pid, n) in [(0x0c37, 16u8), (0x0c17, 24), (0x0c19, 48)] {
        let rig = Rig::new(pid);
        let dev = rig.open().unwrap();
        let lights = dev.clone().lights().unwrap();
        let frame: Vec<_> = (0..n).map(|i| Rgb::new(i * 3 + 3, i * 3 + 2, i * 3 + 1)).collect();
        let packets = n.div_ceil(20);
        rig.clear();
        for pixels in [0, usize::from(n) - 1, usize::from(n) + 1] {
            assert_eq!(lights.show(&vec![Rgb::WHITE; pixels], &limit()).unwrap_err().fault, Fault::NotAllowed);
        }
        lights.release(&limit()).unwrap();
        assert!(rig.sends().is_empty());
        assert_eq!(lights.max_fps(), 30);
        lights.show(&frame, &limit()).unwrap();
        let sent = rig.sends();
        assert!(sent.iter().map(|p| p[1] & 7).eq(1..=3 + packets));
        for (part, bytes) in sent[3..].iter().zip((1..=n * 3).collect::<Vec<_>>().chunks(60)) {
            assert_eq!(&part[2..2 + bytes.len()], bytes);
            assert!(part[2 + bytes.len()..63].iter().all(|b| *b == 0));
        }

        rig.clear();
        lights.show(&vec![Rgb::BLACK; frame.len()], &limit()).unwrap();
        assert!(rig.commands().into_iter().eq((4..=3 + packets).map(|cmd| (cmd, 0))));
        rig.clear();
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        lights.show(&frame, &limit()).unwrap();
        lights.release(&limit()).unwrap();
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        assert_eq!(rig.commands(), [(2, 10), (3, 7), (4, 0), (1, 0)]);
        assert!(!rig.device.state.lock().unwrap().lights);
        dev.set_mode(DeviceMode::Software, &limit()).unwrap();
        rig.clear();
        lights.show(&frame, &limit()).unwrap();
        assert!(rig.sends().iter().map(|p| p[1] & 7).eq(1..=3 + packets));
        assert_eq!(rig.opens(), 1);
    }
}

#[test]
fn handing_back_only_the_lights_preserves_the_program_and_restarts_setup() {
    let rig = Rig::new(0x0c18);
    let dev = rig.open().unwrap();
    let lights = dev.clone().lights().unwrap();
    dev.self_driving().unwrap().set_rules(&rules(2), &limit()).unwrap();
    lights.show(&[Rgb::WHITE; 24], &limit()).unwrap();
    rig.clear();
    lights.release(&limit()).unwrap();
    assert_eq!(rig.commands(), [(2, 10), (3, 7), (4, 0), (1, 0)]);
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Software);
    let status = dev.read(&limit()).unwrap();
    assert_eq!(status.channels[0].duty, Some(67));
    rig.clear();
    lights.show(&[Rgb::WHITE; 24], &limit()).unwrap();
    assert!(rig.sends().iter().map(|p| p[1] & 7).eq(1..=5));
    dev.close();
    assert_eq!(lights.show(&[Rgb::WHITE; 24], &limit()).unwrap_err().fault, Fault::ConnectionLost);
}

#[test]
fn wrap_and_clean_reopen_preserve_the_sequence_across_lighting_and_cooling() {
    let rig = Rig::new(0x0c19);
    let dev = rig.open().unwrap();
    let lights = dev.clone().lights().unwrap();
    for _ in 0..14 {
        lights.show(&[Rgb::BLACK; 48], &limit()).unwrap();
        dev.read(&limit()).unwrap();
    }
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    dev.close();
    let other = rig.open().unwrap();
    assert_eq!(rig.opens(), 2);
    other.read(&limit()).unwrap();
    let sent = rig.sends();
    assert!(sent.len() > 62);
    for (number, packet) in sent.iter().enumerate() {
        assert_eq!(usize::from(packet[1] >> 3), number % 31 + 1);
    }
}
