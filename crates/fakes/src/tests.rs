// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{hid::HidSystem, limit::Limit};
use std::time::Duration;

#[test]
fn independent_devices_share_a_clock_and_broadcast_to_every_listener() {
    let world = World::new();
    let a = world.plug(info(1, "a", 65), Bragi::new(Format::V1, 65));
    let b = world.plug(info(1, "b", 65), Bragi::new(Format::V1, 65));
    let one = world.open(a.info()).unwrap();
    let listener = world.open(a.info()).unwrap();
    let other = world.open(b.info()).unwrap();
    let mut q = [0; 65];
    q[..4].copy_from_slice(&[0, 8, 2, 3]);
    let limit = Limit::time_only(Duration::from_secs(1));
    a.fault(Fault::Late(Duration::from_secs(7)));
    one.write(&q, &limit).unwrap();
    world.advance(Duration::from_secs(6));
    let mut buf = [0; 65];
    assert!(listener.read(&mut buf, &limit).is_err());
    a.firmware.lock().unwrap().events.push_back(vec![44; 65]);
    world.advance(Duration::from_secs(1));
    for conn in [&one, &listener] {
        conn.read(&mut buf, &limit).unwrap();
        assert_eq!(&buf[..5], &[0, 0, 2, 0, 1]);
        conn.read(&mut buf, &limit).unwrap();
        assert_eq!(buf[0], 44);
    }
    assert!(other.read(&mut buf, &limit).is_err());
    a.unplug();
    assert!(listener.read(&mut buf, &limit).unwrap_err().is_lost());
    assert_eq!(world.enumerate(0x1b1c).unwrap(), [b.info().clone()]);
}

#[test]
fn forbidden_commands_panic_in_firmware() {
    for q in [
        &[1, 0x11, 0, 0],
        &[1, 0x13, 0, 0],
        &[1, 3, 0, 3],
        &[1, 3, 0, 9],
        &[13, 1, 3, 0],
        &[13, 1, 5, 0],
        &[13, 1, 6, 0],
        &[13, 1, 0x1e, 0],
        &[0x16, 0, 1, 3],
    ] {
        assert!(
            std::panic::catch_unwind(|| {
                let mut fw = Bragi::new(Format::V1, 65);
                let mut report = vec![0, 8];
                report.extend(q);
                report.resize(65, 0);
                fw.report(&report, Duration::ZERO);
            })
            .is_err()
        );
    }
}
