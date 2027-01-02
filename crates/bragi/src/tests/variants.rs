// SPDX-License-Identifier: GPL-3.0-or-later
//! Synthetic reports. Check the wire shapes independently of the shared simulator.
use super::*;
use nocue_fakes::Firmware;
use std::collections::VecDeque;

#[test]
fn control_and_replies_accept_both_flags_only_at_the_right_address() {
    let hub = Wrapping::Link(0);
    let game = Wrapping::Session { target: 0, session: 2 };
    for marker in [0, 1] {
        let activity = [0, 0, marker, 8, 3, 0xd4, 0xb1];
        assert!(hub.is_control(&activity));
        assert_eq!(hub.reply(&activity), Some(&activity[3..]));
        assert!(!Wrapping::Link(1).is_control(&activity));
        assert!(!hub.is_control(&[0, 0, marker, 2, 0, 1]));
        assert!(hub.reply(&activity[..4]).is_none());
        let reply = [0, 0, marker, 2, 2, 0, 1, 0x9d];
        assert_eq!(game.reply(&reply), Some(&reply[4..]));
        assert!(game.reply(&reply[..5]).is_none());
        for bad in [[0, 1, marker, 2, 2, 0], [0, 0, marker, 1, 2, 0], [1, 0, marker, 2, 2, 0]] {
            assert_eq!(game.reply(&bad), None);
        }
    }
    for marker in [2, 0x80, 0xff] {
        assert!(!hub.is_control(&[0, 0, marker, 8, 0]));
        assert!(game.reply(&[0, 0, marker, 2, 2, 0]).is_none());
    }
}

#[test]
fn short_properties_ignore_retained_payload_and_wrong_sessions_stay_unrelated() {
    let (world, plug, wire) = setup(Format::Session, Wrapping::Session { target: 0, session: 2 });
    let listener = world.open(plug.info()).unwrap();
    let wrong = full(&[0, 0, 0, 1, 2, 0, 2]);
    {
        let mut fw = plug.firmware.lock().unwrap();
        fw.retain_reply_padding();
        fw.main().properties.insert(0x13, vec![9, 7, 4, 6]);
        fw.before_reply.push_back(wrong.clone());
    }
    assert_eq!(wire.call(&limit()).firmware().unwrap(), [9, 7, 4, 6]);
    assert_eq!(wire.event(), Some(wrong));
    plug.firmware.lock().unwrap().echo_request_flag = true;
    assert_eq!(wire.call(&limit()).mode().unwrap(), DeviceMode::Onboard);
    let mut received = [0; 65];
    for _ in 0..3 {
        listener.read(&mut received, &limit()).unwrap();
    }
    assert_eq!(&received[..10], &[0, 0, 1, 2, 2, 0, 1, 7, 4, 6]);
}

#[test]
fn only_status_six_on_the_preliminary_close_is_tolerated() {
    for (fault, error) in [
        (Fault::Wrong { at: 3, byte: 3 }, Error::BadReply),
        (Fault::Short(4), Error::BadReply),
        (Fault::Silent, Error::Timeout),
        (Fault::Unplug, Error::ConnectionLost),
    ] {
        let (_, plug, wire) = setup(Format::V1, Wrapping::V1(0));
        wire.call(&limit()).software(SoftwareMode::Normal).unwrap();
        plug.clear();
        plug.fault(fault);
        assert_eq!(wire.frame(File::RGB, &[1, 2, 3], &limit()).unwrap_err().fault, error);
        assert_eq!(plug.reports(), [full(&[0, 8, 5, 1, 0])]);
    }
    for failing in [1, 2, 3] {
        let (_, plug, wire) = setup(Format::V1, Wrapping::V1(0));
        wire.call(&limit()).software(SoftwareMode::Normal).unwrap();
        plug.clear();
        for _ in 0..failing {
            plug.fault(Fault::Pass);
        }
        plug.fault(Fault::Wrong { at: 3, byte: 6 });
        assert_eq!(wire.call(&limit()).passing(File::DUTIES, &[1, 1, 0, 98, 0]).unwrap_err().fault, Error::BadReply);
        assert_eq!(plug.reports().iter().filter(|r| r[2] == 6).count(), usize::from(failing != 1));
    }
}

#[test]
fn a_receiver_accepts_an_already_closed_handle_only_before_open() {
    let (_, plug, wire) = setup(Format::V1, Wrapping::V1(0));
    plug.firmware.lock().unwrap().main().files.insert(0x24, vec![0x23, 0, 0]);
    for strict in [false, true] {
        plug.firmware.lock().unwrap().main().strict_close = strict;
        assert!(wire.call(&limit()).paired().unwrap().starts_with(&[0x23, 0, 0]));
    }
    for _ in 0..4 {
        plug.fault(Fault::Pass);
    }
    plug.fault(Fault::Wrong { at: 3, byte: 6 });
    assert_eq!(wire.call(&limit()).paired().unwrap_err().fault, Error::BadReply);
}

#[test]
fn wireless_map_reads_exactly_the_known_table_and_never_retries_a_cursor_advance() {
    let world = World::new();
    let mut descriptor = info(0x1bdc, "keys", 65);
    descriptor.interface = Some(1);
    let mut fw = Bragi::new(Format::V1, 65);
    fw.target(1).files.insert(2, vec![0x39; 135]);
    let dev = world.plug(descriptor, fw);
    let wire = Wire::new(world.open(dev.info()).unwrap(), Wrapping::V1(1), mutex()).unwrap();
    wire.call(&limit()).software(SoftwareMode::Wireless).unwrap();
    let update = |before: &[u8], after: &[u8]| wire.call(&limit()).wireless_map(0x1bab, before, after);
    update(&[], &[131]).unwrap();
    dev.firmware.lock().unwrap().target(1).file_info_prefix = None;
    update(&[131], &[]).unwrap();
    assert_eq!(dev.firmware.lock().unwrap().target(1).files[&2], [0x39; 135]);
    dev.clear();
    for _ in 0..3 {
        dev.fault(Fault::Pass);
    }
    dev.fault(Fault::Silent);
    assert_eq!(update(&[], &[131]).unwrap_err().fault, Error::Timeout);
    assert_eq!(dev.reports().iter().map(|r| r[2]).collect::<Vec<_>>(), [2, 13, 9, 8, 5]);
    assert_eq!(dev.firmware.lock().unwrap().target(1).writes.len(), 2);
}

struct Vanguard {
    base: Bragi,
    grants: VecDeque<u16>,
    wrong_nonce: bool,
}

impl Firmware for Vanguard {
    fn report(&mut self, bytes: &[u8], now: Duration) -> Vec<Vec<u8>> {
        if bytes[4] != 0x1b {
            return self.base.report(bytes, now);
        }
        assert_eq!(&bytes[..6], &[0, 0, 1, 0, 0x1b, 1]);
        assert!(bytes[10..].iter().all(|&b| b == 0));
        assert_eq!(self.base.main().mode, 2);
        let mut reply = vec![0; bytes.len()];
        reply[4] = 0x1b;
        reply[6..10].copy_from_slice(&bytes[6..10]);
        reply[6] ^= u8::from(self.wrong_nonce);
        reply[10..12].copy_from_slice(&self.grants.pop_front().unwrap().to_le_bytes());
        vec![reply]
    }
}

fn vanguard(interface: Option<u8>, usage: u16) -> (World, Plug<Vanguard>, Wire) {
    let world = World::new();
    let mut descriptor = info(0x2b0e, "vanguard", 1025);
    descriptor.interface = interface;
    descriptor.usage = usage;
    let mut base = Bragi::new(Format::Session, 1025);
    base.main().properties.insert(0xe1, vec![1]);
    base.main().files.insert(0x48, vec![0x63, 0, 1, 10, 0, 9, 0, 37, 0, 34, 1, 10, 7, 4]);
    let dev = world.plug(descriptor, Vanguard { base, grants: [1, 2].into(), wrong_nonce: false });
    let wire = Wire::new(world.open(dev.info()).unwrap(), Wrapping::Session { target: 0, session: 0 }, mutex()).unwrap();
    (world, dev, wire)
}

#[test]
fn vanguard_game_mode_checks_the_collection_and_the_exact_record_on_both_interfaces() {
    for (interface, usage, expected) in [(Some(1), 1, true), (Some(2), 1, true), (Some(2), 2, false), (Some(3), 1, false), (None, 1, false)]
    {
        let (_, dev, wire) = vanguard(interface, usage);
        assert_eq!(wire.call(&limit()).rapid_trigger().unwrap(), None);
        assert!(dev.reports().is_empty());
        wire.call(&limit()).software(SoftwareMode::Normal).unwrap();
        dev.clear();
        for prefix in [None, Some([0x3e, 0xf2])] {
            dev.firmware.lock().unwrap().base.main().file_info_prefix = prefix;
            let read = wire.call(&limit()).rapid_trigger().unwrap();
            if !expected {
                assert_eq!(read, None);
                assert!(dev.reports().is_empty());
                continue;
            }
            assert_eq!(read, Some(RapidTrigger { enabled: true, press: 7, release: 4, can_toggle: true }));
            let reports = dev.reports();
            assert!(reports[..2].iter().all(|r| r.starts_with(&[0, 0, 1, 0, 0x1b, 1])));
            assert!(reports[2].starts_with(&[0, 0, 1, 2, 2, 0xe1, 0]));
            assert!(reports[2..].iter().all(|r| r.starts_with(&[0, 0, 1, 2])));
        }
        if expected {
            dev.clear();
            dev.firmware.lock().unwrap().base.main().files.get_mut(&0x48).unwrap().push(0);
            assert_eq!(wire.call(&limit()).edit_rapid_trigger(RapidEdit::Press(6)).unwrap_err().fault, Error::BadReply);
            assert_eq!(dev.reports().iter().map(|r| r[4]).collect::<Vec<_>>(), [2, 13, 9, 5]);
        }
    }
}

#[test]
fn vanguard_refuses_unconfirmed_sessions_without_retrying_or_touching_the_record() {
    for (grants, wrong_nonce, fault, error) in [
        (vec![2], false, Fault::Wrong { at: 5, byte: 0x0f }, Error::BadReply),
        (vec![2], false, Fault::Silent, Error::Timeout),
        (vec![2], true, Fault::Pass, Error::BadReply),
        (vec![0], false, Fault::Pass, Error::BadReply),
        (vec![0x102], false, Fault::Pass, Error::BadReply),
        (vec![1, 1], false, Fault::Pass, Error::BadReply),
        (vec![1, 3], false, Fault::Pass, Error::BadReply),
    ] {
        let (_, dev, wire) = vanguard(Some(2), 1);
        wire.call(&limit()).software(SoftwareMode::Normal).unwrap();
        dev.clear();
        let attempts = grants.len();
        {
            let mut fw = dev.firmware.lock().unwrap();
            fw.grants = grants.into();
            fw.wrong_nonce = wrong_nonce;
        }
        dev.fault(fault);
        assert_eq!(wire.call(&limit()).rapid_trigger().unwrap_err().fault, error);
        assert_eq!(wire.call(&limit()).rapid_trigger().unwrap(), None);
        assert_eq!(wire.call(&limit()).edit_rapid_trigger(RapidEdit::Press(6)).unwrap_err().fault, Error::NotAllowed);
        assert_eq!(dev.reports().len(), attempts);
        assert!(dev.reports().iter().all(|r| r.starts_with(&[0, 0, 1, 0, 0x1b, 1])));
        assert_eq!(wire.call(&limit()).mode().unwrap(), DeviceMode::Software);
    }
}

#[test]
fn vanguard_rechecks_the_session_after_release_and_reconnect_even_for_an_edit() {
    let (world, dev, wire) = vanguard(Some(2), 1);
    wire.call(&limit()).software(SoftwareMode::Normal).unwrap();
    assert!(wire.call(&limit()).rapid_trigger().unwrap().is_some());
    wire.call(&limit()).set_mode(DeviceMode::Onboard).unwrap();
    dev.clear();
    assert_eq!(wire.call(&limit()).rapid_trigger().unwrap(), None);
    assert!(dev.reports().is_empty());
    wire.call(&limit()).software(SoftwareMode::Normal).unwrap();
    dev.firmware.lock().unwrap().grants.push_back(2);
    dev.clear();
    wire.call(&limit()).edit_rapid_trigger(RapidEdit::Press(7)).unwrap();
    assert!(dev.reports()[0].starts_with(&[0, 0, 1, 0, 0x1b, 1]));
    assert!(dev.reports()[1].starts_with(&[0, 0, 1, 2, 2, 0xe1]));
    wire.close();
    let reopened = Wire::new(world.open(dev.info()).unwrap(), Wrapping::Session { target: 0, session: 0 }, mutex()).unwrap();
    reopened.call(&limit()).software(SoftwareMode::Normal).unwrap();
    dev.firmware.lock().unwrap().grants.push_back(3);
    dev.clear();
    assert_eq!(reopened.call(&limit()).edit_rapid_trigger(RapidEdit::Press(6)).unwrap_err().fault, Error::BadReply);
    assert_eq!(dev.reports().len(), 1);
    assert!(dev.reports()[0].starts_with(&[0, 0, 1, 0, 0x1b, 1]));
}
