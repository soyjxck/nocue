// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{
    device::{DeviceMode, Fault as Error},
    hid::HidSystem,
    limit::{Limit, Stop},
};
use nocue_fakes::{Bragi, Fault, Format, Plug, World, info};
use nocue_hid::SharedMutex;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

mod recovery;
mod variants;

fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(2))
}
fn mutex() -> Arc<SharedMutex> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    Arc::new(SharedMutex::new(&format!(r"Local\bragi-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))))
}
fn setup(format: Format, wrapping: Wrapping) -> (World, Plug<Bragi>, Wire) {
    let world = World::new();
    let dev = world.plug(info(0x4000, "a", 65), Bragi::new(format, 65));
    let wire = Wire::new(world.open(dev.info()).unwrap(), wrapping, mutex()).unwrap();
    (world, dev, wire)
}
fn full(data: &[u8]) -> Vec<u8> {
    let mut v = data.to_vec();
    v.resize(65, 0);
    v
}

#[test]
fn exact_wrappings_and_interleaved_input() {
    for (format, wrapping, request, reply) in [
        (Format::V1, Wrapping::V1(2), vec![0, 10, 2, 19], vec![0, 2, 2, 0]),
        (Format::Link, Wrapping::Link(2), vec![0, 2, 1, 2, 19], vec![0, 2, 0, 2, 0]),
        (Format::Session, Wrapping::Session { target: 2, session: 1 }, vec![0, 2, 1, 1, 2, 19], vec![0, 2, 0, 1, 2, 0]),
        (Format::ReportId, Wrapping::ReportId(1), vec![2, 9, 2, 19], vec![1, 1, 2, 0]),
    ] {
        let (world, plug, wire) = setup(format, wrapping);
        let tap = world.open(plug.info()).unwrap();
        {
            let mut fw = plug.firmware.lock().unwrap();
            fw.target(1);
            fw.target(2);
            fw.before_reply.push_back(full(&[0, 0, 1, 0x36]));
        }
        assert_eq!(wire.call(&limit()).firmware().unwrap(), [2, 0, 19, 0]);
        assert_eq!(plug.reports(), [full(&request)]);
        assert_eq!(wire.event(), Some(full(&[0, 0, 1, 0x36])));
        let mut buf = [0; 65];
        tap.read(&mut buf, &limit()).unwrap();
        tap.read(&mut buf, &limit()).unwrap();
        assert_eq!(buf.as_slice(), full(&[&reply[..], &[2, 0, 19, 0]].concat()));
    }
}

#[test]
fn kept_reads_first_and_writes_only_once_even_on_missing_ack() {
    let (_world, dev, wire) = setup(Format::V1, Wrapping::V1(0));
    dev.firmware.lock().unwrap().main().properties.insert(2, vec![0, 0]);
    let p = Property::<2>::kept(2).unwrap();
    let budget = limit();
    let mut call = wire.call(&budget);
    assert!(call.set_kept(p, 333u16.to_le_bytes()).unwrap());
    assert!(!call.set_kept(p, 333u16.to_le_bytes()).unwrap());
    assert_eq!(dev.reports(), [full(&[0, 8, 2, 2]), full(&[0, 8, 1, 2, 0, 77, 1]), full(&[0, 8, 2, 2])]);
    dev.fault(Fault::Pass);
    dev.fault(Fault::Silent);
    assert_eq!(call.set_kept(p, [5, 0]).unwrap_err().fault, Error::Timeout);
    assert!(!call.set_kept(p, [5, 0]).unwrap());
    assert_eq!(dev.firmware.lock().unwrap().main().kept_writes, 2);
    assert!(Property::<1>::kept(3).is_err());
    assert!(call.set_kept(Property::MODE, [3]).is_err());
    assert!(call.passing(File::stored(0x60), &[7]).is_err());
    assert!(call.configure_ports(7, false, |_| Ok(())).is_err());
}

#[test]
fn only_active_jobs_use_software_and_the_last_one_releases() {
    let (_world, dev, wire) = setup(Format::ReportId, Wrapping::ReportId(0));
    dev.firmware.lock().unwrap().main().properties.insert(15, 800u16.to_le_bytes().to_vec());
    let shared = SharedDevice::new(wire, SoftwareMode::Normal);
    assert_eq!(shared.wire().call(&limit()).property(Property::BATTERY).unwrap(), 800u16.to_le_bytes());
    assert_eq!(dev.reports().len(), 1);
    let lights = shared.acquire(&limit()).unwrap();
    let keys = shared.acquire(&limit()).unwrap();
    assert_eq!(dev.reports().len(), 4);
    lights.release(&limit()).unwrap();
    assert_eq!(dev.firmware.lock().unwrap().main().mode, 2);
    drop(keys);
    assert_eq!(dev.firmware.lock().unwrap().main().mode, 1);
    assert_eq!(dev.reports().len(), 7);
}

#[test]
fn failed_first_job_rolls_back_and_wire_can_be_reused() {
    let (_world, dev, wire) = setup(Format::Session, Wrapping::Session { target: 0, session: 1 });
    let shared = SharedDevice::new(wire, SoftwareMode::Wireless);
    dev.firmware.lock().unwrap().reject = Some(2);
    assert!(shared.acquire(&limit()).is_err());
    assert_eq!(dev.firmware.lock().unwrap().main().mode, 1);
    let job = shared.acquire(&limit()).unwrap();
    assert_eq!(dev.firmware.lock().unwrap().main().mode, 6);
    job.release(&limit()).unwrap();
    assert_eq!(dev.firmware.lock().unwrap().main().mode, 1);
}

#[test]
fn receiver_and_child_share_one_handle_and_modes_are_independent() {
    let (world, dev, wire) = setup(Format::Session, Wrapping::Session { target: 0, session: 2 });
    let paired = [vec![0x24, 0, 2], vec![12; 74]].concat();
    {
        let mut fw = dev.firmware.lock().unwrap();
        fw.main().files.insert(0x24, paired.clone());
        fw.target(1).timeout = Some(Duration::from_secs(5));
    }
    assert!(wire.call(&limit()).paired().unwrap().starts_with(&paired));
    let child = wire.at(Wrapping::Session { target: 1, session: 1 }).unwrap();
    child.call(&limit()).login([1, 2, 3, 4]).unwrap();
    child.call(&limit()).software(SoftwareMode::Normal).unwrap();
    assert_eq!(wire.call(&limit()).mode().unwrap(), DeviceMode::Onboard);
    assert_eq!(child.call(&limit()).mode().unwrap(), DeviceMode::Software);
    world.advance(Duration::from_secs(6));
    assert_eq!(child.call(&limit()).mode().unwrap(), DeviceMode::Onboard);
    assert_eq!(dev.open_count(), 1);
    wire.close();
    assert!(child.call(&limit()).mode().unwrap_err().is_lost());
}

#[test]
fn short_wrong_doubled_silent_and_unplugged() {
    let (_world, dev, wire) = setup(Format::V1, Wrapping::V1(0));
    for fault in [Fault::Short(5), Fault::Wrong { at: 3, byte: 3 }] {
        dev.fault(fault);
        assert_eq!(wire.call(&limit()).firmware().unwrap_err().fault, Error::BadReply);
    }
    for fault in [Fault::Double, Fault::Silent, Fault::Wrong { at: 2, byte: 0 }] {
        dev.fault(fault);
        assert_eq!(wire.call(&limit()).firmware().unwrap(), [2, 0, 19, 0]);
    }
    dev.fault(Fault::Unplug);
    assert!(wire.call(&limit()).firmware().unwrap_err().is_lost());
}

#[test]
fn planar_frame_uses_handle_zero_and_yields_on_stop() {
    let (_world, dev, wire) = setup(Format::V1, Wrapping::V1(0));
    wire.call(&limit()).set_mode(DeviceMode::Software).unwrap();
    dev.clear();
    let data = (1..=90).collect::<Vec<u8>>();
    assert!(wire.frame(File::PLANES, &data, &limit()).unwrap());
    let sent = dev.reports();
    assert_eq!(sent[0], full(&[0, 8, 5, 1, 0]));
    assert_eq!(sent[1], full(&[0, 8, 13, 0, 1]));
    assert_eq!(sent[2], [&[0, 8, 6, 0, 90, 0, 0, 0][..], &data[..57]].concat());
    assert_eq!(sent[3], full(&[&[0, 8, 7, 0][..], &data[57..]].concat()));
    let stop = Stop::new();
    stop.request();
    assert_eq!(wire.frame(File::PLANES, &data, &Limit::new(Duration::from_secs(1), &stop)).unwrap_err().fault, Error::Stopped);
    assert_eq!(dev.reports().len(), 4);
}
#[test]
fn rgb_data_length_excludes_type_only_when_requested() {
    use nocue_fakes::RgbLength;
    for (format, file, wrong, n) in
        [(RgbLength::DataOnly, File::RGB_DATA_ONLY, File::RGB, 6), (RgbLength::WithType, File::RGB, File::RGB_DATA_ONLY, 8)]
    {
        let (_world, dev, wire) = setup(Format::ReportId, Wrapping::ReportId(0));
        dev.firmware.lock().unwrap().main().rgb_length = format;
        wire.call(&limit()).software(SoftwareMode::Normal).unwrap();
        dev.clear();
        let rgb = [1, 2, 3, 4, 5, 6];
        assert!(wire.frame(file, &rgb, &limit()).unwrap());
        assert_eq!(dev.reports()[2], full(&[2, 8, 6, 0, n, 0, 0, 0, 18, 0, 1, 2, 3, 4, 5, 6]));
        assert_eq!(wire.frame(wrong, &rgb, &limit()).unwrap_err().fault, Error::BadReply);
        assert_eq!(dev.firmware.lock().unwrap().main().writes.len(), 1);
    }
}
#[test]
fn mic_indicator_is_a_kept_zero_or_two() {
    let (_world, dev, wire) = setup(Format::ReportId, Wrapping::ReportId(0));
    dev.firmware.lock().unwrap().main().properties.insert(0xd4, vec![0]);
    let p = Property::<1>::kept(0xd4).unwrap();
    assert!(wire.call(&limit()).set_kept(p, [1]).is_err());
    assert!(dev.reports().is_empty());
    assert!(wire.call(&limit()).set_kept(p, [2]).unwrap());
    assert!(!wire.call(&limit()).set_kept(p, [2]).unwrap());
    assert_eq!(dev.reports()[1], full(&[2, 8, 1, 0xd4, 0, 2]));
    assert_eq!(dev.firmware.lock().unwrap().main().kept_writes, 1);
}
#[test]
fn a_failed_handoff_skips_the_preliminary_question_but_keeps_both_confirmations() {
    let (_world, dev, wire) = setup(Format::V1, Wrapping::V1(0));
    assert!(!wire.release(&limit(), false, || false).unwrap());
    assert_eq!(dev.reports().len(), 2);
    dev.clear();
    assert!(wire.release(&limit(), true, || true).is_err());
    assert!(dev.reports().is_empty());
    assert!(wire.release(&limit(), true, || false).unwrap());
    assert_eq!(dev.reports(), [full(&[0, 8, 1, 3, 0, 1]), full(&[0, 8, 2, 3]), full(&[0, 8, 2, 3])]);
}
#[test]
fn unplug_during_extra_probe_keeps_the_received_temperature() {
    let (_world, dev, wire) = setup(Format::V1, Wrapping::V1(0));
    wire.call(&limit()).software(SoftwareMode::Normal).unwrap();
    dev.firmware.lock().unwrap().main().files.insert(0x21, vec![16, 0, 1, 0, 48, 2]);
    dev.fault(Fault::Pass);
    dev.fault(Fault::Pass);
    dev.fault(Fault::UnplugAfterRead);
    let data = wire.call(&limit()).temperatures(|d| Some(i16::from_le_bytes([d[2], d[3]]))).unwrap();
    assert_eq!(&data[..4], &[1, 0, 48, 2]);
    assert!(wire.call(&limit()).mode().unwrap_err().is_lost());
}

#[test]
fn stop_after_first_packet_abandons_the_frame_and_reopens_cleanly() {
    struct Halt(Bragi, Stop);
    impl nocue_fakes::Firmware for Halt {
        fn report(&mut self, data: &[u8], now: Duration) -> Vec<Vec<u8>> {
            let replies = self.0.report(data, now);
            if data[2] == 6 {
                self.1.request();
            }
            replies
        }
    }
    let world = World::new();
    let stop = Stop::new();
    let dev = world.plug(info(0x4000, "frames", 65), Halt(Bragi::new(Format::V1, 65), stop.clone()));
    let mutex = SharedMutex::new(&format!(r"Local\bragi-frame-{}", std::process::id()));
    let wire = Wire::new(world.open(dev.info()).unwrap(), Wrapping::V1(0), Arc::new(mutex)).unwrap();
    wire.call(&limit()).set_mode(DeviceMode::Software).unwrap();
    dev.clear();
    let data = [4; 144];
    assert_eq!(wire.frame(File::RGB, &data, &Limit::new(Duration::from_secs(2), &stop)).unwrap_err().fault, Error::Stopped);
    assert_eq!(dev.reports().len(), 3);
    assert!(dev.firmware.lock().unwrap().0.main().writes.is_empty());
    dev.clear();
    assert!(wire.frame(File::RGB, &data, &limit()).unwrap());
    assert_eq!(dev.reports()[0], full(&[0, 8, 5, 1, 0]));
    assert_eq!(dev.firmware.lock().unwrap().0.main().writes.len(), 1);
}

#[test]
fn keyboard_stream_and_button_map_use_their_own_handles() {
    for (colour, keys) in [(Handle::One, Handle::Two), (Handle::Zero, Handle::One), (Handle::Zero, Handle::Two)] {
        let (_world, dev, wire) = setup(Format::V1, Wrapping::V1(0));
        wire.call(&limit()).software(SoftwareMode::Normal).unwrap();
        dev.clear();
        let (h, k) = (colour as u8, keys as u8);
        let pixels = File::RGB.on(colour);
        let map = File::BUTTONS.on(keys);
        wire.frame(pixels, &[42; 66], &limit()).unwrap();
        wire.call(&limit()).passing(map, &[0x39; 70]).unwrap();
        wire.frame(pixels, &[1, 2, 3], &limit()).unwrap();
        let sent = dev.reports();
        assert_eq!(sent.len(), 9);
        assert_eq!(sent[0], full(&[0, 8, 5, 1, h]));
        assert_eq!(sent[1], full(&[0, 8, 13, h, 34]));
        assert_eq!(sent[2], [vec![0, 8, 6, h, 68, 0, 0, 0, 18, 0], vec![42; 55]].concat());
        assert_eq!(sent[3], full(&[vec![0, 8, 7, h], vec![42; 11]].concat()));
        assert_eq!(sent[4], full(&[0, 8, 13, k, 2]));
        assert_eq!(sent[5], [vec![0, 8, 6, k, 70, 0, 0, 0], vec![0x39; 57]].concat());
        assert_eq!(sent[6], full(&[vec![0, 8, 7, k], vec![0x39; 13]].concat()));
        assert_eq!(sent[7], full(&[0, 8, 5, 1, k]));
        assert_eq!(sent[8], full(&[0, 8, 6, h, 5, 0, 0, 0, 18, 0, 1, 2, 3]));
        let mut fw = dev.firmware.lock().unwrap();
        assert_eq!(fw.main().open_file(h), Some(0x22));
        assert_eq!(fw.main().open_file(k), None);
        assert_eq!(fw.main().files[&2], [0x39; 70]);
        assert_eq!(fw.main().kept_writes, 0);
        drop(fw);
        assert!(wire.call(&limit()).passing(File::BUTTONS.on(colour), &[1]).is_err());
        assert_eq!(dev.reports().len(), 9);
    }
}

#[test]
fn file_one_can_carry_typed_rgb_instead_of_planes() {
    let (_world, dev, wire) = setup(Format::V1, Wrapping::V1(0));
    dev.firmware.lock().unwrap().main().rgb_file_01 = true;
    wire.call(&limit()).software(SoftwareMode::Normal).unwrap();
    dev.clear();
    assert!(wire.frame(File::RGB_01, &[3, 2, 1], &limit()).unwrap());
    assert_eq!(dev.reports()[1], full(&[0, 8, 13, 0, 1]));
    assert_eq!(dev.reports()[2], full(&[0, 8, 6, 0, 5, 0, 0, 0, 18, 0, 3, 2, 1]));
    assert_eq!(wire.frame(File::PLANES, &[3, 2, 1], &limit()).unwrap_err().fault, Error::BadReply);
}

#[test]
fn paired_device_count_follows_the_type_for_both_generations_including_an_empty_list() {
    for (fmt, wrap, start) in [(Format::V1, Wrapping::V1(0), 2), (Format::Session, Wrapping::Session { target: 0, session: 2 }, 4)] {
        let (_world, dev, wire) = setup(fmt, wrap);
        for n in [0, 1, 2, 7, 8, 255] {
            let mut image = vec![0x23, 0, n];
            for i in 0..n.min(7) {
                image.extend([0x1c, 0x1b, 0, 0, 0x41, 0x2b, i + 1, 34]);
                image.extend([b'a' + i; 34]);
            }
            dev.clear();
            dev.firmware.lock().unwrap().main().files.insert(0x24, image.clone());
            let result = wire.call(&limit()).paired();
            if n > 7 {
                assert_eq!(result.unwrap_err().fault, Error::BadReply);
            } else {
                assert!(result.unwrap().starts_with(&image));
                let packets = dev.reports();
                assert_eq!(packets.iter().filter(|p| p[start] == 8).count(), usize::from(n.max(1)));
            }
            assert_eq!(dev.firmware.lock().unwrap().main().open_file(0), None);
        }
    }
}

#[test]
fn peripheral_properties_include_the_bank_byte_and_only_change_once() {
    let (_world, dev, wire) = setup(Format::V1, Wrapping::V1(0));
    for p in [0x3c, 0x44, 0x0113, 0x0114].into_iter().chain(0xb7..=0xbf) {
        dev.firmware.lock().unwrap().main().properties.insert(p, vec![0]);
        let prop = Property::<1>::kept(p).unwrap();
        let [lo, hi] = p.to_le_bytes();
        dev.clear();
        assert!(wire.call(&limit()).set_kept(prop, [1]).unwrap());
        assert!(!wire.call(&limit()).set_kept(prop, [1]).unwrap());
        assert_eq!(dev.reports(), [full(&[0, 8, 2, lo, hi]), full(&[0, 8, 1, lo, hi, 1]), full(&[0, 8, 2, lo, hi])]);
    }
    assert_eq!(dev.firmware.lock().unwrap().main().kept_writes, 13);
    assert!(Property::<1>::kept(0x13).is_err());
}

#[test]
fn gesture_writes_require_a_verified_route_range_and_current_value() {
    let world = World::new();
    let mut descriptor = info(0x2b00, "receiver", 65);
    descriptor.interface = Some(1);
    let dev = world.plug(descriptor, Bragi::new(Format::V1, 65));
    let mutex = SharedMutex::new(&format!(r"Local\bragi-tilt-{}", std::process::id()));
    let receiver = Wire::new(world.open(dev.info()).unwrap(), Wrapping::V1(0), Arc::new(mutex)).unwrap();
    let child = receiver.at(Wrapping::V1(2)).unwrap();
    assert!(!receiver.supports_tilt(0x1bb2));
    assert!(child.supports_tilt(0x1bb2));
    assert!(!child.supports_tilt(0x1b9e));
    assert!(!child.supports_tilt(0x1bab));
    let edit = |address, expected, wanted| child.call(&limit()).edit_tilt(0x1bb2, address, expected, wanted);
    for (address, expected, wanted) in [(3, 0, 1), (0xb8, 10, 0), (0xb9, 30, 45), (0xba, 50, 90), (0xbb, 2, 1), (0xbf, 0, 2)] {
        assert_eq!(edit(address, expected, wanted).unwrap_err().fault, Error::NotAllowed);
    }
    assert!(dev.reports().is_empty());
    dev.firmware.lock().unwrap().target(2).properties.insert(0xb9, vec![40]);
    assert_eq!(edit(0xb9, 20, 30).unwrap_err().fault, Error::BadReply);
    assert_eq!(dev.reports(), [full(&[0, 10, 2, 0xb9])]);
    dev.clear();
    dev.fault(Fault::Pass);
    dev.fault(Fault::Silent);
    assert_eq!(edit(0xb9, 40, 30).unwrap_err().fault, Error::Timeout);
    assert_eq!(dev.reports(), [full(&[0, 10, 2, 0xb9]), full(&[0, 10, 1, 0xb9, 0, 30])]);
    edit(0xb9, 40, 30).unwrap();
    assert_eq!(dev.firmware.lock().unwrap().target(2).kept_writes, 1);
}

#[test]
fn a_vendor_event_listener_is_independent_of_an_in_flight_command() {
    use std::sync::mpsc;
    struct Paused(mpsc::Sender<()>, mpsc::Receiver<()>);
    impl nocue_fakes::Firmware for Paused {
        fn report(&mut self, _: &[u8], _: Duration) -> Vec<Vec<u8>> {
            self.0.send(()).unwrap();
            self.1.recv_timeout(Duration::from_secs(2)).unwrap();
            vec![full(&[0, 0, 5, 1]), full(&[0, 0, 0x12, 0])]
        }
    }
    let world = World::new();
    let (entered, wait) = mpsc::channel();
    let (release, stopped) = mpsc::channel();
    let command = world.plug(info(1, "keyboard", 65), Paused(entered, stopped));
    let mut event_info = command.info().clone();
    event_info.usage = 2;
    event_info.interface = Some(2);
    event_info.output_len = 0;
    event_info.path.push_str("-vendor-events");
    let events = world.plug(event_info, Bragi::new(Format::V1, 65));
    let listener = world.open(events.info()).unwrap();
    let mutex = SharedMutex::new(&format!(r"Local\bragi-event-{}", std::process::id()));
    let wire = Wire::new(world.open(command.info()).unwrap(), Wrapping::V1(0), Arc::new(mutex)).unwrap();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| wire.call(&limit()).ping());
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        events.inject(full(&[0, 0, 5, 1]));
        let mut bytes = [0; 65];
        assert_eq!(listener.read(&mut bytes, &limit()).unwrap(), 65);
        assert_eq!(bytes[2], 5);
        assert!(events.reports().is_empty());
        release.send(()).unwrap();
        worker.join().unwrap().unwrap();
        assert_eq!(wire.event().unwrap()[2], 5);
    });
}
