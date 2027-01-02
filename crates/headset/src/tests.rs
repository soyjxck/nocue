// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::model::MODELS;
use nocue_core::{
    device::{Family, Found},
    hid::{HidInfo, HidSystem},
    limit::Stop,
};
use nocue_fakes::{Bragi, Fault as Damage, Firmware, Format, Plug, RgbLength, World, info};
use nocue_hid::SharedMutex;
use std::sync::atomic::AtomicUsize;

fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(3))
}
fn padded(bytes: &[u8], len: usize) -> Vec<u8> {
    let mut v = bytes.to_vec();
    v.resize(len, 0);
    v
}
fn model(pid: u16) -> Model {
    *MODELS.iter().find(|m| m.usb == pid).unwrap()
}

struct Sim {
    bragi: Bragi,
    target: u8,
    model: Model,
    status: [u8; 5],
    firmware: [u8; 5],
    mode: u8,
    stop: Option<(u8, Stop)>,
    ignore_setting: Option<u8>,
    lit: bool,
}
impl Firmware for Sim {
    fn report(&mut self, q: &[u8], now: Duration) -> Vec<Vec<u8>> {
        if let Some((cmd, stop)) = &self.stop
            && q[2] == *cmd
        {
            stop.request();
        }
        if self.model.bragi() {
            assert_eq!(q.len(), 64);
            if self.model.wireless() && !self.model.planes() && q[1] == 8 {
                assert_eq!(q, padded(&[2, 8, 2, 0x13], 64));
                return self.bragi.report(q, now);
            }
            assert_eq!(&q[..2], &[2, 8 + self.target]);
            let used = match q[2] {
                1 if q[3] == 3 => {
                    assert_eq!(q[4], 0);
                    assert!(matches!(q[5], 1 | 2));
                    6
                }
                1 => {
                    assert_eq!(self.bragi.target(self.target).mode, 2);
                    assert_eq!(q[4], 0);
                    match q[3] {
                        2 | 0x47 => {
                            let n = u16::from_le_bytes([q[5], q[6]]);
                            assert!(n <= 1000 && n.is_multiple_of(10));
                            7
                        }
                        0xe => {
                            let n = u32::from_le_bytes(q[5..9].try_into().unwrap());
                            assert!((60000..=5_400_000).contains(&n) && n.is_multiple_of(60000));
                            9
                        }
                        0xd | 0x46 if q[5] <= 1 => 6,
                        0xd1 if q[5] <= 2 => 6,
                        0xd2 | 0xd3 if matches!(q[5], 1 | 2) => 6,
                        0xd4 if matches!(q[5], 0 | 2) => 6,
                        _ => panic!("unexpected kept setting"),
                    }
                }
                2 if matches!(q[3], 2 | 3 | 0xd..=0x10 | 0x12 | 0x13 | 0x46 | 0x47 | 0xa6 | 0x8e | 0xd1..=0xd4) => 4,
                5 if q[3] == 1 => 4,
                0xd => {
                    assert_eq!(&q[3..5], &[0, if self.model.planes() { 1 } else { 0x22 }]);
                    5
                }
                6 => {
                    let size = self.model.zones().len() * 3;
                    assert_eq!(&q[3..8], &[0, size as u8, 0, 0, 0]);
                    if self.model.planes() {
                        8 + size
                    } else {
                        assert_eq!(&q[8..10], &[0x12, 0]);
                        10 + size
                    }
                }
                0x12 if self.model.wireless() => 3,
                _ => panic!("unexpected command"),
            };
            assert!(q[used..].iter().all(|b| *b == 0));
            if q[2] == 1 && self.ignore_setting == Some(q[3]) {
                let id = u16::from(q[3]);
                let old = self.bragi.target(self.target).properties[&id].clone();
                let ack = self.bragi.report(q, now);
                self.bragi.target(self.target).properties.insert(id, old);
                return ack;
            }
            return self.bragi.report(q, now);
        }
        assert_eq!(q.len(), 20);
        match q[0] {
            0xc9 => {
                assert!(q[2..].iter().all(|v| *v == 0));
                match q[1] {
                    0x64 => vec![self.status.to_vec()],
                    0x65 => vec![vec![0x65, self.mode, 0, 0, 0]],
                    0x66 if matches!(self.model.series, Series::Void | Series::Surround) => vec![self.firmware.to_vec()],
                    _ => panic!("unexpected query"),
                }
            }
            0xcb => {
                assert_eq!(self.mode, 0);
                assert!(matches!(q[3], 0xff | 0x30));
                assert_eq!(q, padded(&[0xcb, 1, 5, q[3]], 20));
                self.lit = q[3] == 0xff;
                // Unsolicited status can coincide with a write, including the last before unplug.
                vec![self.status.to_vec()]
            }
            _ => panic!("must never take the mute button"),
        }
    }
}

fn setup(m: Model) -> (HeadsetFamily, Plug<Sim>) {
    setup_in(m, Arc::new(World::new()))
}

fn setup_in(m: Model, world: Arc<World>) -> (HeadsetFamily, Plug<Sim>) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let mut desc = info(m.usb, "test", 64);
    desc.interface = m.interface.or(Some(3));
    desc.usage_page = m.page();
    if m.series == Series::Consumer {
        desc.input_len = 3;
        desc.output_len = 0;
    } else if !m.bragi() {
        desc.input_len = 5;
        desc.output_len = 20;
    }
    let target = u8::from(m.wireless() || m.usb == 0x0a3d);
    let mut bragi = Bragi::new(Format::ReportId, 64);
    let fw = bragi.target(target);
    fw.rgb_length = RgbLength::DataOnly;
    fw.properties.extend([
        (2, 1000u16.to_le_bytes().to_vec()),
        (0xd, vec![1]),
        (0xe, 900000u32.to_le_bytes().to_vec()),
        (0x0f, 810u16.to_le_bytes().to_vec()),
        (0x10, vec![1]),
        (0x12, m.radio.to_le_bytes().to_vec()),
        (0x46, vec![1]),
        (0x47, 500u16.to_le_bytes().to_vec()),
        (0xa6, vec![0]),
        (0x8e, vec![0]),
        (0xd1, vec![0]),
        (0xd2, vec![1]),
        (0xd3, vec![2]),
        (0xd4, vec![2]),
    ]);
    let status = [0x64, 0, 0x80 | 63, if m.wireless() { 177 } else { 16 }, 5];
    let firmware = [0x66, 3, 8, 2, 14];
    let plug = world.plug(desc, Sim { model: m, bragi, target, status, firmware, mode: 0, stop: None, ignore_setting: None, lit: true });
    let name = format!(r"Local\nocue-headset-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    (HeadsetFamily::with_mutex(world, Arc::new(SharedMutex::new(&name))), plug)
}

fn meters(f: &HeadsetFamily) -> Vec<Found> {
    Family::<dyn MeterDevice>::find(f).unwrap()
}
fn lights(f: &HeadsetFamily) -> Vec<Found> {
    Family::<dyn LightingDevice>::find(f).unwrap()
}
fn rx(f: &HeadsetFamily) -> Arc<dyn MeterDevice> {
    let family = f.receivers();
    let id = family.find().unwrap().pop().unwrap().id;
    family.open(&id, &Options::new(), &limit()).unwrap().unwrap()
}
fn meter(f: &HeadsetFamily) -> Arc<dyn MeterDevice> {
    Family::<dyn MeterDevice>::open(f, &meters(f)[0].id, &Options::new(), &limit()).unwrap().unwrap()
}
fn light(f: &HeadsetFamily, options: &Options) -> Arc<dyn LightingDevice> {
    Family::<dyn LightingDevice>::open(f, &lights(f)[0].id, options, &limit()).unwrap().unwrap()
}
fn enabled() -> Options {
    Options::from([("lights".into(), OptionValue::Switch(true))])
}
fn set_options(dev: &dyn Device) {
    for option in dev.options() {
        let (good, bad) = match option.kind {
            OptionKind::Number { max, .. } => (OptionValue::Number(max - 1), OptionValue::Number(i32::MAX)),
            OptionKind::Switch => (OptionValue::Switch(option.value != OptionValue::Switch(true)), OptionValue::Number(1)),
            OptionKind::Choice(items) => (
                items.into_iter().map(|c| OptionValue::Choice(c.id)).find(|v| *v != option.value).unwrap(),
                OptionValue::Choice(String::new()),
            ),
            _ => panic!(),
        };
        assert_eq!(dev.set_option(&option.id, &bad, &limit()).unwrap_err().fault, Fault::NotAllowed);
        dev.set_option(&option.id, &good, &limit()).unwrap();
        dev.set_option(&option.id, &good, &limit()).unwrap();
        assert_eq!(dev.options().into_iter().find(|x| x.id == option.id).unwrap().value, good);
        if option.id == "noise" {
            dev.set_option("noise", &option.value, &limit()).unwrap();
        }
    }
}

#[test]
fn readings_reject_stale_short_noisy_missing_and_impossible_answers() {
    let (f, plug) = setup(model(0xa62));
    let dev = meter(&f);
    plug.fault(Damage::Double);
    assert_eq!(dev.read(&limit()).unwrap()[0], battery(81.));
    for fault in [Damage::Wrong { at: 2, byte: 0x0e }, Damage::Late(Duration::from_secs(1)), Damage::Silent, Damage::Short(4)] {
        plug.fault(fault);
        assert_eq!(dev.read(&limit()).unwrap()[0], battery(81.));
    }
    for fault in [Damage::Wrong { at: 4, byte: 2 }, Damage::Wrong { at: 5, byte: 1 }, Damage::Short(4)] {
        plug.fault(Damage::Pass);
        plug.fault(fault);
        assert!(!dev.read(&limit()).unwrap().iter().any(|m| m.id == "charging"));
    }
    let mut sim = lock(&plug.firmware);
    sim.bragi.before_reply.push_back(padded(&[0xe, 1, 1], 64));
    sim.bragi.main().properties.extend([(15, vec![0xff, 0xff]), (16, vec![4]), (0x8e, vec![2])]);
    drop(sim);
    assert!(dev.read(&limit()).unwrap().is_empty());
    lock(&plug.firmware).bragi.main().silent = true;
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::Timeout);
}

#[test]
fn exact_planar_and_interleaved_frames_with_mute_priority() {
    for (pid, prefix, colors) in [
        (0xa62, vec![2, 8, 6, 0, 9, 0, 0, 0], vec![1, 4, 255, 2, 5, 0, 3, 6, 0]),
        (0xa97, vec![2, 9, 6, 0, 6, 0, 0, 0, 0x12, 0], vec![1, 2, 3, 255, 0, 0]),
        (0x2a08, vec![2, 9, 6, 0, 6, 0, 0, 0, 0x12, 0], vec![1, 2, 3, 4, 5, 6]),
    ] {
        let (f, plug) = setup(model(pid));
        let _rx = model(pid).wireless().then(|| rx(&f));
        let dev = light(&f, &enabled());
        {
            let mut sim = lock(&plug.firmware);
            let t = sim.target;
            sim.bragi.target(t).properties.insert(model(pid).mic().unwrap(), vec![1]);
        }
        dev.show(&[Rgb::new(1, 2, 3), Rgb::new(4, 5, 6), Rgb::new(7, 8, 9)][..dev.led_count()], &limit()).unwrap();
        assert_eq!(plug.reports().last().unwrap(), &padded(&[prefix, colors].concat(), 64));
        dev.set_option("lights", &OptionValue::Switch(false), &limit()).unwrap();
        assert_eq!(lock(&plug.firmware).bragi.target(u8::from(model(pid).wireless())).mode, 1);
    }
}

#[test]
fn classic_never_takes_mute_and_validates_status() {
    let (f, plug) = setup(model(0xa51));
    let _rx = rx(&f);
    let dev = meter(&f);
    assert_eq!(
        dev.read(&limit()).unwrap(),
        vec![
            battery(63.),
            flag("charging", "Charging", true),
            flag("battery.low", "Battery low", false),
            flag("battery.critical", "Battery critical", false),
            flag("battery.full", "Fully charged", false),
            flag("muted", "Microphone boom raised", true)
        ]
    );
    lock(&plug.firmware).status = [0x64, 0, 101, 177, 4];
    assert_eq!(
        dev.read(&limit()).unwrap(),
        vec![
            flag("charging", "Charging", false),
            flag("battery.low", "Battery low", false),
            flag("battery.critical", "Battery critical", false),
            flag("battery.full", "Fully charged", true),
            flag("muted", "Microphone boom raised", false)
        ]
    );
    for fault in [
        Damage::Late(Duration::from_secs(1)),
        Damage::Short(4),
        Damage::Silent,
        Damage::Wrong { at: 0, byte: 0x65 },
        Damage::Wrong { at: 4, byte: 9 },
    ] {
        plug.fault(fault);
        assert!(dev.read(&limit()).is_err());
    }
    let lamp = light(&f, &Options::new());
    lock(&plug.firmware).mode = 1;
    assert!(lamp.show(&[Rgb::BLACK], &limit()).is_err());
    assert!(plug.reports().iter().all(|q| q[0] == 0xc9));
    lock(&plug.firmware).mode = 0;
    lamp.show(&[Rgb::BLACK], &limit()).unwrap();
    assert!(!lock(&plug.firmware).lit);
    lamp.close();
    assert!(lock(&plug.firmware).lit);
    let colors = [Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)];
    assert_eq!(classic::rgb(&colors), [0xcb, 6, 0x1c, 1, 0x1d, 4, 0x16, 2, 0x18, 5, 0x17, 3, 0x19, 6]);
    assert_eq!(classic::rgb(&colors[..1]), [0xcb, 3, 0x1c, 1, 0x16, 2, 0x17, 3]);
}

#[test]
fn a_failed_request_to_relight_the_earcups_still_needs_a_handback() {
    let (f, plug) = setup(model(0xa51));
    let _rx = rx(&f);
    let lamp = light(&f, &Options::new());
    lamp.show(&[Rgb::BLACK], &limit()).unwrap();
    lock(&plug.firmware).mode = 1;
    assert!(lamp.show(&[Rgb::WHITE], &limit()).is_err());
    assert!(!lock(&plug.firmware).lit);
    lock(&plug.firmware).mode = 0;
    lamp.close();
    assert!(lock(&plug.firmware).lit);
}

#[test]
fn wired_void_surround_reads_boom_and_firmware_without_changing_modes() {
    for pid in [0x0a30, 0x0a31, 0x0a18, 0x0a1e, 0x0a1f, 0x0a53, 0x0a57] {
        let (f, plug) = setup(model(pid));
        assert!(lights(&f).is_empty());
        let dev = meter(&f);
        assert_eq!(dev.identity().firmware.as_deref(), Some("2.14"));
        assert_eq!(dev.read(&limit()).unwrap(), [flag("muted", "Microphone boom raised", true)]);
        lock(&plug.firmware).status = [0x64, 0, 0, 16, 0];
        assert_eq!(dev.read(&limit()).unwrap(), [flag("muted", "Microphone boom raised", false)]);
        assert_eq!(plug.reports(), [0x66, 0x64, 0x64].map(|report| padded(&[0xc9, report], 20)));
        lock(&plug.firmware).status = [0x64, 0, 0, 177, 1];
        assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
    }
}

#[test]
fn classic_battery_warnings_come_from_the_headset() {
    for pid in [0x0a51, 0x0a38, 0x0a4f] {
        let (f, plug) = setup(model(pid));
        let _rx = rx(&f);
        let dev = meter(&f);
        for charge in 1..=5 {
            lock(&plug.firmware).status = [0x64, 0, 4, 177, charge];
            let readings = dev.read(&limit()).unwrap();
            if pid != 0x0a51 && charge == 3 {
                assert!(!readings.iter().any(|r| r.id == "battery.low"));
            } else {
                assert!(readings.contains(&flag("battery.low", "Battery low", (2..=3).contains(&charge))));
            }
            if pid == 0x0a51 {
                assert!(readings.contains(&flag("battery.critical", "Battery critical", charge == 3)));
                assert!(readings.contains(&flag("battery.full", "Fully charged", charge == 4)));
            } else {
                assert!(!readings.iter().any(|r| matches!(r.id.as_str(), "battery.critical" | "battery.full")));
            }
        }
    }
}

#[test]
fn receiver_and_headset_versions_stay_distinct_and_refresh_on_radio_reconnect() {
    let (f, plug) = setup(model(0x0a51));
    let receiver = rx(&f);
    assert_eq!(receiver.identity().firmware.as_deref(), Some("3.08"));
    let head = meter(&f);
    assert_eq!(head.identity().firmware.as_deref(), Some("2.14"));
    plug.clear();
    let lamp = light(&f, &Options::new());
    assert_eq!(head.identity(), lamp.identity());
    assert!(plug.reports().is_empty());
    lock(&plug.firmware).status[3] = 51;
    receiver.read(&limit()).unwrap();
    lock(&plug.firmware).firmware = [0x66, 3, 8, 2, 15];
    lock(&plug.firmware).status[3] = 177;
    receiver.read(&limit()).unwrap();
    assert_eq!(meter(&f).identity().firmware.as_deref(), Some("2.15"));
    assert!(head.read(&limit()).unwrap_err().is_lost());

    let (f, plug) = setup(model(0x2a08));
    lock(&plug.firmware).bragi.main().properties.insert(0x13, vec![1, 3, 8, 0]);
    let receiver = rx(&f);
    let head = meter(&f);
    assert_eq!(receiver.identity().firmware.as_deref(), Some("1.3.8"));
    assert_eq!(head.identity().firmware.as_deref(), Some("2.0.19"));
    let packets = plug.reports();
    assert_eq!(packets[0], padded(&[2, 8, 2, 0x13], 64));
    assert_eq!(packets.last().unwrap(), &padded(&[2, 9, 2, 0x13], 64));
}

#[test]
fn hs80_max_recognizes_receiver_firmware_zero_major_and_checks_the_headset_id_before_exposing_controls() {
    let (family, plug) = setup(model(0x0a97));
    {
        let mut sim = lock(&plug.firmware);
        sim.bragi.main().properties.insert(0x13, vec![0, 0x10, 0x76, 0]);
        sim.bragi.target(1).properties.insert(0x12, vec![0x97, 0x0a]);
    }
    let receiver = rx(&family);
    assert_eq!(receiver.identity().firmware.as_deref(), Some("0.16.118"));
    assert_eq!(
        receiver.read(&limit()).unwrap(),
        [flag("radio.connected", "Headset connected", false), flag("radio.mismatch", "Unexpected device 0A97 (expected 0A96)", true)]
    );
    assert!(meters(&family).is_empty() && lights(&family).is_empty());
    lock(&plug.firmware).bragi.target(1).properties.insert(0x12, vec![0x96, 0x0a]);
    assert_eq!(receiver.read(&limit()).unwrap(), [flag("radio.connected", "Headset connected", true)]);
    assert_eq!(meters(&family).len(), 1);
    assert_eq!(lights(&family).len(), 1);
    assert!(plug.reports().iter().all(|q| q[2] == 2));
    receiver.close();
    for version in [[0, 0, 0, 0], [0, 1, 0, 0], [0, 0xff, 20, 0]] {
        lock(&plug.firmware).bragi.main().properties.insert(0x13, version.to_vec());
        let receiver = rx(&family);
        assert!(receiver.identity().firmware.is_none());
        receiver.close();
    }
}

#[test]
fn no_version_is_better_than_a_stale_or_malformed_one() {
    for fault in [Damage::Silent, Damage::Short(3), Damage::Wrong { at: 3, byte: 255 }] {
        let (f, plug) = setup(model(0xa52));
        plug.fault(fault);
        let dev = meter(&f);
        assert!(dev.identity().firmware.is_none());
        assert_eq!(dev.read(&limit()).unwrap(), [flag("muted", "Microphone boom raised", true)]);
    }
    let (f, plug) = setup(model(0xa62));
    plug.fault(Damage::Wrong { at: 4, byte: 7 });
    let dev = meter(&f);
    assert!(dev.identity().firmware.is_none());
    assert!(dev.read(&limit()).unwrap().contains(&battery(81.0)));
}

#[test]
fn interrupt_or_unplug_during_each_part_of_a_frame() {
    for n in 0..8 {
        let (f, plug) = setup(model(0xa62));
        let dev = light(&f, &enabled());
        for _ in 0..n {
            plug.fault(Damage::Pass);
        }
        plug.fault(Damage::Unplug);
        assert!(dev.show(&[Rgb::WHITE; 3], &limit()).unwrap_err().is_lost());
        dev.close();
        assert_eq!(plug.open_count(), 0);
    }
    let (f, plug) = setup(model(0xa62));
    let dev = light(&f, &enabled());
    let stop = Stop::new();
    lock(&plug.firmware).stop = Some((0xd, stop.clone()));
    let stopped = Limit::new(Duration::from_secs(1), &stop);
    assert_eq!(dev.show(&[Rgb::WHITE; 3], &stopped).unwrap_err().fault, Fault::Stopped);
    assert_eq!(lock(&plug.firmware).bragi.main().mode, 1);
    assert!(!plug.reports().iter().any(|r| r[2] == 6));
}

#[test]
fn a_refused_frame_or_lost_option_ack_hands_back_without_repeating_writes() {
    let (f, plug) = setup(model(0xa62));
    let dev = light(&f, &enabled());
    for _ in 0..7 {
        plug.fault(Damage::Pass);
    }
    plug.fault(Damage::Silent);
    assert!(dev.show(&[Rgb::WHITE; 3], &limit()).is_err());
    assert_eq!(lock(&plug.firmware).bragi.main().mode, 1);
    for _ in 0..6 {
        plug.fault(Damage::Pass);
    }
    plug.fault(Damage::Silent);
    assert!(dev.set_option("sidetone_level", &OptionValue::Number(70), &limit()).is_err());
    let mut sim = lock(&plug.firmware);
    assert_eq!(sim.bragi.main().kept_writes, 1);
    assert_eq!(sim.bragi.main().mode, 1);
}

#[test]
fn losing_a_handback_reply_cannot_reenable_headset_lighting() {
    for lost in 0..3 {
        let (f, plug) = setup(model(0x0a64));
        let _rx = rx(&f);
        let lamp = light(&f, &enabled());
        lamp.show(&[Rgb::WHITE; 3], &limit()).unwrap();
        assert_eq!(lock(&plug.firmware).bragi.target(1).mode, 2);
        for _ in 0..lost {
            plug.fault(Damage::Pass);
        }
        plug.fault(Damage::Silent);
        // A retry by the shared wire may recover the handback.
        let _ = lamp.set_option("lights", &OptionValue::Switch(false), &limit());
        assert!(lamp.options().iter().any(|o| o.id == "lights" && o.value == OptionValue::Switch(false)));
        plug.clear();
        lamp.show(&[Rgb::WHITE; 3], &limit()).unwrap();
        assert!(plug.reports().is_empty());
    }
}

#[test]
fn even_an_unconfirmed_handback_revokes_lighting_consent() {
    let (f, plug) = setup(model(0x0a64));
    let _rx = rx(&f);
    let lamp = light(&f, &enabled());
    lamp.show(&[Rgb::WHITE; 3], &limit()).unwrap();
    lock(&plug.firmware).bragi.target(1).silent = true;
    assert!(lamp.set_option("lights", &OptionValue::Switch(false), &limit()).is_err());
    lock(&plug.firmware).bragi.target(1).silent = false;
    assert!(lamp.options().iter().any(|o| o.id == "lights" && o.value == OptionValue::Switch(false)));
    plug.clear();
    lamp.show(&[Rgb::WHITE; 3], &limit()).unwrap();
    assert!(plug.reports().is_empty());
}

#[test]
fn threads_share_one_wire_and_closing_one_does_not_close_the_other() {
    let (f, plug) = setup(model(0xa62));
    let lamp = light(&f, &enabled());
    let dev = meter(&f);
    thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..20 {
                lamp.show(&[Rgb::WHITE; 3], &limit()).unwrap();
            }
        });
        scope.spawn(|| {
            for _ in 0..20 {
                assert_eq!(dev.read(&limit()).unwrap()[0], battery(81.));
            }
        });
    });
    assert_eq!(plug.open_count(), 1);
    dev.close();
    lamp.show(&[Rgb::BLACK; 3], &limit()).unwrap();
    lamp.close();
    assert_eq!(plug.open_count(), 0);
    assert_eq!(lock(&plug.firmware).bragi.main().mode, 1);
}

#[test]
fn every_row_shared_connection_options_release_and_hot_unplug() {
    let mut ids = std::collections::BTreeSet::new();
    for &m in MODELS {
        assert!(ids.insert(m.usb));
        let (f, plug) = setup(m);
        assert_eq!(f.receivers().find().unwrap().len(), usize::from(m.wireless()));
        assert_eq!(meters(&f).is_empty(), m.wireless());
        assert!(plug.reports().is_empty());
        let receiver = m.wireless().then(|| rx(&f));
        let heads = meters(&f);
        assert_eq!(heads.len(), 1);
        assert_eq!(heads[0].parent.as_deref(), receiver.as_ref().map(|r| r.identity().id.as_str()));
        assert!(!heads[0].is_tested);
        let dev = meter(&f);
        assert_eq!(dev.kind(), Some(nocue_core::state::DeviceKind::Headset));
        if let Some(rx) = &receiver {
            assert_eq!(rx.kind(), Some(nocue_core::state::DeviceKind::Accessory));
        }
        let readings = dev.read(&limit()).unwrap();
        assert_eq!(readings.iter().any(|r| r.id == "battery"), m.bragi() || m.wireless());
        assert_eq!(lights(&f).len(), usize::from(m.lights()));
        let lamp = m.lights().then(|| light(&f, &Options::new()));
        assert_eq!(plug.open_count(), if m.usb == 0x0a55 { 2 } else { 1 });
        assert_eq!(lock(&plug.firmware).bragi.target(u8::from(m.wireless())).mode, 1);
        if let Some(lamp) = &lamp {
            assert!(dev.options().is_empty());
            assert_eq!(lamp.identity(), dev.identity());
            assert_eq!(lamp.kind(), dev.kind());
            assert_eq!(lamp.show(&[], &limit()).unwrap_err().fault, Fault::NotAllowed);
            let frame = vec![Rgb::BLACK; lamp.led_count()];
            if m.bragi() {
                plug.clear();
                lamp.show(&frame, &limit()).unwrap();
                assert!(plug.reports().is_empty());
            }
            set_options(&**lamp);
            lamp.show(&frame, &limit()).unwrap();
            if m.bragi() {
                let mut sim = lock(&plug.firmware);
                let target = sim.target;
                assert_eq!(sim.bragi.target(target).mode, 2);
                assert!(!sim.bragi.target(target).writes.is_empty());
            } else {
                assert!(!lock(&plug.firmware).lit);
            }
            lamp.release(&limit()).unwrap();
            assert!(lock(&plug.firmware).lit);
            lamp.close();
            assert!(lamp.show(&frame, &limit()).unwrap_err().is_lost());
        } else {
            set_options(&*dev);
        }
        {
            let mut sim = lock(&plug.firmware);
            let target = sim.target;
            assert_eq!(sim.bragi.target(target).mode, 1);
        }
        dev.close();
        assert!(dev.read(&limit()).unwrap_err().is_lost());
        let dev = meter(&f);
        plug.unplug();
        assert!(meters(&f).is_empty());
        assert!(dev.read(&limit()).unwrap_err().is_lost());
        if let Some(rx) = receiver {
            rx.close();
            assert!(dev.read(&limit()).unwrap_err().is_lost());
        }
        dev.close();
        assert_eq!(plug.open_count(), 0);
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_silent_receiver_can_probe_while_a_simulated_cooler_holds_its_turn() {
    assert!(SharedMutex::isolate_for_tests());
    let world = Arc::new(World::new());
    let (_, plug) = setup_in(model(0x0a64), world.clone());
    lock(&plug.firmware).bragi.target(1).silent = true;
    let f = HeadsetFamily::new(world);
    let cooler = SharedMutex::new(nocue_hid::CORSAIR_MUTEX);
    let _held = cooler.acquire(Duration::ZERO, &limit(), &AtomicBool::new(false)).unwrap().unwrap();
    thread::scope(|scope| {
        scope.spawn(|| {
            let receiver = rx(&f);
            plug.clear();
            assert_eq!(receiver.read(&limit()).unwrap(), [flag("radio.connected", "Headset connected", false)]);
            assert!(plug.reports().iter().any(|r| r[2..4] == [2, 0x12]));
        });
    });
}

#[test]
fn receiver_tracks_sleep_wake_close_and_wrong_children() {
    let (f, plug) = setup(model(0x0a64));
    lock(&plug.firmware).bragi.target(1).silent = true;
    let receiver = rx(&f);
    let connected = |on| assert_eq!(receiver.read(&limit()).unwrap(), [flag("radio.connected", "Headset connected", on)]);
    connected(false);
    assert!(meters(&f).is_empty());
    {
        let mut sim = lock(&plug.firmware);
        sim.bragi.target(1).silent = false;
        sim.bragi.target(1).properties.insert(0x12, vec![1, 2]);
    }
    assert_eq!(
        receiver.read(&limit()).unwrap(),
        [flag("radio.connected", "Headset connected", false), flag("radio.mismatch", "Unexpected device 0201 (expected 0A62)", true),]
    );
    assert!(meters(&f).is_empty());
    lock(&plug.firmware).bragi.target(1).properties.insert(0x12, vec![0x62, 0x0a]);
    connected(true);
    let dev = meter(&f);
    lock(&plug.firmware).bragi.target(1).silent = true;
    connected(false);
    assert!(lights(&f).is_empty());
    lock(&plug.firmware).bragi.target(1).silent = false;
    connected(true);
    assert!(dev.read(&limit()).unwrap_err().is_lost());
    let lamp = light(&f, &enabled());
    lamp.show(&[Rgb::WHITE; 3], &limit()).unwrap();
    receiver.close();
    assert!(meters(&f).is_empty());
    assert_eq!(lock(&plug.firmware).bragi.target(1).mode, 1);
    assert!(lamp.show(&[Rgb::WHITE; 3], &limit()).unwrap_err().is_lost());
    assert_eq!(plug.open_count(), 0);
}

#[test]
fn a_replacement_on_an_active_headset_link_never_receives_the_old_lighting_jobs_handback() {
    let (f, plug) = setup(model(0x0a64));
    let receiver = rx(&f);
    let lamp = light(&f, &enabled());
    lamp.show(&[Rgb::WHITE; 3], &limit()).unwrap();
    assert_eq!(lock(&plug.firmware).bragi.target(1).mode, 2);
    lock(&plug.firmware).bragi.target(1).properties.insert(0x12, vec![0x69, 0x0a]);
    plug.clear();
    let readings = receiver.read(&limit()).unwrap();
    assert_eq!(readings[1], flag("radio.mismatch", "Unexpected device 0A69 (expected 0A62)", true));
    assert!(lamp.show(&[Rgb::WHITE; 3], &limit()).unwrap_err().is_lost());
    lamp.close();
    receiver.close();
    let reports = plug.reports();
    assert_eq!(reports.len(), 1);
    assert_eq!(&reports[0][2..4], &[2, 0x12]);
    assert_eq!(plug.open_count(), 0);

    lock(&plug.firmware).bragi.target(1).properties.insert(0x12, vec![0x62, 0x0a]);
    let receiver = rx(&f);
    assert_eq!(receiver.read(&limit()).unwrap(), [flag("radio.connected", "Headset connected", true)]);
    assert_eq!(meters(&f).len(), 1);
}

#[test]
fn byte_examples_from_virtuoso_and_void_v2() {
    // HeadsetControl tests/test_corsair_virtuoso.cpp, test_corsair_void_v2w.cpp. Packet facts only.
    for (pid, target, level) in [(0x0a62, 0, 1000u16), (0x0a3d, 1, 990), (0x0a64, 1, 810), (0x2a08, 1, 380)] {
        let (f, plug) = setup(model(pid));
        let _rx = model(pid).wireless().then(|| rx(&f));
        let dev = meter(&f);
        plug.clear();
        lock(&plug.firmware).bragi.target(target).properties.insert(0xf, level.to_le_bytes().to_vec());
        let values = dev.read(&limit()).unwrap();
        assert_eq!(values[0], battery(f64::from(level) / 10.));
        assert_eq!(values[1], flag("charging", "Charging", true));
        let reports = plug.reports();
        assert_eq!(reports[0], padded(&[2, 8 + target, 2, 15], 64));
        assert_eq!(reports[1], padded(&[2, 8 + target, 2, 16], 64));
        assert_eq!(reports[2], reports[1]);
        assert!(reports.iter().all(|q| q[2] == 2));
    }
}

#[test]
fn kept_is_compared_and_written_once_even_on_reopen() {
    let (f, plug) = setup(model(0xa62));
    let opts = Options::from([("sleep".into(), OptionValue::Number(5)), ("sidetone_level".into(), OptionValue::Number(87))]);
    let lamp = light(&f, &opts);
    assert_eq!(lock(&plug.firmware).bragi.main().kept_writes, 2);
    let sent = plug.reports();
    assert!(sent.contains(&padded(&[2, 8, 1, 0xe, 0, 0xe0, 0x93, 4, 0], 64)));
    assert!(sent.contains(&padded(&[2, 8, 1, 0x47, 0, 0x66, 3], 64)));
    lamp.close();
    plug.clear();
    let lamp = light(&f, &opts);
    assert!(plug.reports().iter().all(|q| q[2] == 2));
    lamp.set_option("sleep", &OptionValue::Number(0), &limit()).unwrap();
    assert!(plug.reports().contains(&padded(&[2, 8, 1, 0xd], 64)));
    assert_eq!(lock(&plug.firmware).bragi.main().kept_writes, 3);
}

#[test]
fn an_unconfirmed_restore_is_bounded_across_reopens_and_leaves_other_options_available() {
    let (f, plug) = setup(model(0x0a62));
    lock(&plug.firmware).ignore_setting = Some(0x47);
    let mut opts = enabled();
    opts.insert("sidetone_level".into(), OptionValue::Number(20));
    for _ in 0..8 {
        let dev = light(&f.clone(), &opts);
        assert!(dev.options().iter().any(|o| o.id == "sidetone_level" && o.value == OptionValue::Number(50)));
        assert!(dev.options().iter().any(|o| o.id == "lights" && o.value == OptionValue::Switch(true)));
        dev.close();
    }
    assert_eq!(lock(&plug.firmware).bragi.main().kept_writes, 4);
    lock(&plug.firmware).ignore_setting = None;
    opts.insert("sleep".into(), OptionValue::Number(5));
    let dev = light(&f, &opts);
    assert_eq!(lock(&plug.firmware).bragi.main().kept_writes, 5);
    dev.set_option("sidetone_level", &OptionValue::Number(20), &limit()).unwrap();
    assert_eq!(lock(&plug.firmware).bragi.main().kept_writes, 6);
}

#[test]
fn rejecting_a_kept_write_does_not_stop_the_next_setting() {
    let (f, plug) = setup(model(0x0a62));
    let mut opts = enabled();
    opts.insert("sidetone_level".into(), OptionValue::Number(20));
    // Identify the kept write on a control run instead of assuming the
    // number of firmware and mode queries.
    let (control, reference) = setup(model(0x0a62));
    light(&control, &opts).close();
    let write = reference.reports().iter().position(|q| q[2..4] == [1, 0x47]).unwrap();
    lock(&plug.firmware).bragi.reject = Some(write + 1);
    let lamp = light(&f, &opts);
    assert!(lamp.options().iter().any(|o| o.id == "sidetone_level" && o.value == OptionValue::Number(50)));
    assert!(lamp.options().iter().any(|o| o.id == "lights" && o.value == OptionValue::Switch(true)));
    assert_eq!(lock(&plug.firmware).bragi.main().kept_writes, 0);
    assert_eq!(lock(&plug.firmware).bragi.main().mode, 1);
}

#[test]
fn failed_restore_on_an_unlit_headset_keeps_meter_and_live_settings() {
    let (f, plug) = setup(model(0x0a8f));
    let _rx = rx(&f);
    lock(&plug.firmware).ignore_setting = Some(0x47);
    let opts = Options::from([("sidetone_level".into(), OptionValue::Number(20))]);
    let dev = Family::<dyn MeterDevice>::open(&f, &meters(&f)[0].id, &opts, &limit()).unwrap().unwrap();
    lock(&plug.firmware).bragi.target(1).properties.insert(0x47, 300u16.to_le_bytes().to_vec());
    assert_eq!(dev.read(&limit()).unwrap()[0], battery(81.));
    assert!(dev.options().iter().any(|o| o.id == "sidetone_level" && o.value == OptionValue::Number(30)));
    assert_eq!(lock(&plug.firmware).bragi.target(1).kept_writes, 1);
}

#[test]
fn meter_refreshes_the_lighting_handles_kept_options_without_writing() {
    let (f, plug) = setup(model(0x2a02));
    let _rx = rx(&f);
    let dev = meter(&f);
    lock(&plug.firmware).bragi.target(1).properties.insert(0xd1, vec![1]);
    let lamp = light(&f, &enabled());
    let noise = || lamp.options().into_iter().find(|o| o.id == "noise").unwrap();
    assert_eq!(noise().value, OptionValue::Choice("on".into()));
    plug.clear();
    for (reported, expected) in [(9, "on"), (0, "off")] {
        lock(&plug.firmware).bragi.target(1).properties.insert(0xd1, vec![reported]);
        dev.read(&limit()).unwrap();
        assert_eq!(noise().value, OptionValue::Choice(expected.into()));
        assert_eq!(noise().usual, OptionValue::Choice("on".into()));
    }
    assert!(dev.options().is_empty());
    assert!(lamp.options().iter().any(|o| o.id == "lights" && o.value == OptionValue::Switch(true)));
    assert!(plug.reports().iter().all(|q| q[2] == 2));
}

#[test]
fn kept_changes_require_readback_even_when_the_device_acknowledges_them() {
    use OptionValue::{Choice, Number, Switch};
    for (pid, property, name, wanted) in [
        (0x0a62, 0x0e, "sleep", Number(4)),
        (0x0a62, 0x0d, "sleep", Number(0)),
        (0x0a62, 0x47, "sidetone_level", Number(20)),
        (0x0a3d, 0x02, "brightness", Number(5)),
        (0x0a97, 0x46, "sidetone", Switch(true)),
        (0x2a02, 0xd1, "noise", Choice("on".into())),
        (0x2a02, 0xd2, "left_wheel", Choice("bluetooth".into())),
        (0x2a02, 0xd3, "right_wheel", Choice("system".into())),
        (0x2a02, 0xd4, "mic_light", Switch(false)),
    ] {
        let (family, plug) = setup(model(pid));
        let _rx = model(pid).wireless().then(|| rx(&family));
        let lamp = light(&family, &Options::new());
        let initial = lamp.options();
        lock(&plug.firmware).ignore_setting = Some(property);
        plug.clear();
        assert_eq!(lamp.set_option(name, &wanted, &limit()).unwrap_err().fault, Fault::BadReply);
        assert_eq!(lamp.options(), initial);
        let mut sim = lock(&plug.firmware);
        let target = sim.target;
        assert_eq!(sim.bragi.target(target).mode, 1);
        assert_eq!(sim.bragi.target(target).kept_writes, 1);
        let sent = plug.reports();
        let handed_back = sent.iter().position(|q| q[2..6] == [1, 3, 0, 1]).unwrap();
        assert_eq!(sent[handed_back..].iter().filter(|q| q[2..4] == [2, property]).count(), 2);
    }
}

#[test]
fn incompatible_modes_are_not_implicitly_changed_and_restore_in_either_direction() {
    use OptionValue::{Choice, Switch};
    let (f, plug) = setup(model(0x2a02));
    let _rx = rx(&f);
    lock(&plug.firmware).bragi.target(1).properties.insert(0x46, vec![0]);
    let lamp = light(&f, &Options::new());
    assert_eq!(lamp.set_option("noise", &Choice("on".into()), &limit()).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(lock(&plug.firmware).bragi.target(1).kept_writes, 0);
    lamp.close();
    let opts = Options::from([("sidetone".into(), Switch(false)), ("noise".into(), Choice("on".into()))]);
    let lamp = light(&f, &opts);
    let writes: Vec<_> = plug.reports().iter().filter(|q| q[2] == 1 && q[3] != 3).map(|q| (q[3], q[5])).collect();
    assert_eq!(writes, [(0x46, 1), (0xd1, 1)]);
    assert_eq!(lamp.set_option("sidetone", &Switch(true), &limit()).unwrap_err().fault, Fault::NotAllowed);
    lamp.close();
    plug.clear();
    let opts = Options::from([("sidetone".into(), Switch(true)), ("noise".into(), Choice("off".into()))]);
    let lamp = light(&f, &opts);
    let writes: Vec<_> = plug.reports().iter().filter(|q| q[2] == 1 && q[3] != 3).map(|q| (q[3], q[5])).collect();
    assert_eq!(writes, [(0xd1, 0), (0x46, 0)]);
    assert_eq!(lock(&plug.firmware).bragi.target(1).mode, 1);
    lamp.close();
}

#[test]
fn identity_and_length_checks_keep_other_collections_silent() {
    let (f, plug) = setup(model(0xa6a));
    let receiver = rx(&f);
    assert_eq!(meters(&f)[0].parent.as_deref(), Some(receiver.identity().id.as_str()));
    receiver.close();
    assert_eq!(plug.open_count(), 0);
    let world = Arc::new(World::new());
    let mut wrong = info(0xa62, "mock", 64);
    wrong.interface = Some(3);
    wrong.usage_page = 0xffc2;
    let other = world.plug(wrong, Bragi::new(Format::ReportId, 64));
    let family = HeadsetFamily::new(world.clone());
    assert!(meters(&family).is_empty());
    let mut short = info(0xa62, "bad/key", 63);
    short.interface = Some(3);
    let too_short = world.plug(short, Bragi::new(Format::ReportId, 64));
    let found = meters(&family);
    assert_eq!(found[0].id, "headset:0A62");
    assert!(Family::<dyn MeterDevice>::open(&family, &found[0].id, &Options::new(), &limit()).is_err());
    assert!(other.reports().is_empty() && too_short.reports().is_empty());
}

#[test]
fn unplug_at_every_exchange_from_receiver_probe_through_release() {
    fn cycle(f: &HeadsetFamily, m: Model) -> DeviceResult<()> {
        let _rx = if m.wireless() {
            let family = f.receivers();
            let id = family.find()?.pop().ok_or_else(gone)?.id;
            Some(family.open(&id, &Options::new(), &limit())?.ok_or_else(gone)?)
        } else {
            None
        };
        let id = Family::<dyn MeterDevice>::find(f)?.pop().ok_or_else(gone)?.id;
        let dev = Family::<dyn MeterDevice>::open(f, &id, &Options::new(), &limit())?.ok_or_else(gone)?;
        dev.read(&limit())?;
        if m.lights() {
            let lamp = Family::<dyn LightingDevice>::open(f, &id, &enabled(), &limit())?.ok_or_else(gone)?;
            lamp.show(&vec![Rgb::BLACK; lamp.led_count()], &limit())?;
            lamp.release(&limit())?;
        }
        Ok(())
    }
    for &m in MODELS {
        let (f, plug) = setup(m);
        cycle(&f, m).unwrap();
        for n in 0..plug.reports().len() {
            let (f, plug) = setup(m);
            for _ in 0..n {
                plug.fault(Damage::Pass);
            }
            plug.fault(Damage::Unplug);
            let result = cycle(&f, m);
            assert!(result.is_err(), "{:04x} at {n}", m.usb);
            assert!(meters(&f).is_empty());
            assert_eq!(plug.open_count(), 0);
        }
    }
}

#[test]
fn products_only_lists_usb_ids_for_the_respective_job() {
    let family = HeadsetFamily::new(Arc::new(World::new()));
    let lights = Family::<dyn LightingDevice>::products(&family);
    let meters = Family::<dyn MeterDevice>::products(&family);
    let mut buttons = Family::<dyn nocue_core::key::KeyDevice>::products(&family);
    buttons.sort_unstable();
    assert_eq!(buttons, [0x0a55, 0x0a8f, 0x0a97, 0x2a0c, 0x2a0f, 0x2a1a]);
    let receivers = family.receivers().products();
    assert_eq!(meters.len(), MODELS.len());
    assert!(!meters.contains(&0x2a00)); // Radio address, no wired VIRTUOSO MAX driver.
    assert!(receivers.contains(&0x2a02));
    for m in MODELS {
        assert!(meters.contains(&m.usb));
        assert_eq!(lights.contains(&m.usb), m.lights());
        assert_eq!(receivers.contains(&m.usb), m.wireless());
    }
}

struct InputOnly;
impl Firmware for InputOnly {
    fn report(&mut self, _: &[u8], _: Duration) -> Vec<Vec<u8>> {
        panic!("The optional input collection must not receive commands.")
    }
}

struct ConsumerSystem(Arc<World>);
struct ConsumerInput(Box<dyn HidConnection>);

impl HidSystem for ConsumerSystem {
    fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
        self.0.enumerate(vendor)
    }
    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        Ok(Box::new(ConsumerInput(self.0.open(info)?)))
    }
}

impl HidConnection for ConsumerInput {
    fn info(&self) -> &HidInfo {
        self.0.info()
    }
    fn usb_version(&self) -> Option<u16> {
        Some(0x0110)
    }
    fn consumer_usages(&self, report: &[u8]) -> Option<Vec<u16>> {
        // HeadsetControl #594 has a bitmap on report 06. The other layout
        // is deliberately synthetic: the driver must leave decoding to HID.
        match report {
            [6, bits, 0] if self.info().product_id == 0x2a13 => {
                let usages = [0xe9, 0xea, 0xe2, 0xcd, 0xb5, 0xb6, 0xb1, 0xb7];
                Some(usages.into_iter().enumerate().filter_map(|(i, usage)| (bits & (1 << i) != 0).then_some(usage)).collect())
            }
            [99, 0, 0] => Some(vec![]),
            [99, lo, hi] => Some(vec![u16::from_le_bytes([*lo, *hi])]),
            _ => None,
        }
    }
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        self.0.read(report, limit)
    }
    fn discard_input(&self) -> DeviceResult<()> {
        self.0.discard_input()
    }
    fn close(&self) {
        self.0.close();
    }
    fn write(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        panic!("a media listener cannot send commands")
    }
    fn set_feature(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        panic!("a media listener cannot set features")
    }
    fn get_feature(&self, _: &mut [u8], _: &Limit) -> DeviceResult<()> {
        panic!("a media listener cannot request features")
    }
}

#[test]
fn standard_consumer_activity_is_passive_and_only_reports_observed_controls() {
    use nocue_core::key::KeyDevice;
    for pid in [0x0a06, 0x0a3b, 0x0a4d, 0x0a58, 0x0a5f, 0x0a61, 0x0a86, 0x0a87, 0x0a92, 0x1b1b, 0x1b1d, 0x2a13] {
        let world = Arc::new(World::new());
        let family = HeadsetFamily::new(Arc::new(ConsumerSystem(world.clone())));
        let keys: &dyn Family<dyn KeyDevice> = &family;
        let hs35 = pid == 0x2a13;
        let desc = HidInfo { usage_page: 0x0c, output_len: 0, interface: Some(if hs35 { 0 } else { 3 }), ..info(pid, "headset", 3) };
        let input = world.plug(desc, InputOnly);
        let dev = meter(&family);
        assert_eq!(dev.identity().firmware.as_deref(), Some("USB 1.10"));
        assert!(dev.options().is_empty());
        assert!(dev.set_option("sidetone", &OptionValue::Switch(true), &limit()).is_err());
        assert!(lights(&family).is_empty() && family.receivers().find().unwrap().is_empty());
        assert!(keys.find().unwrap().is_empty());
        assert!(keys.open(&dev.identity().id, &Options::new(), &limit()).unwrap().is_none());
        assert!(dev.read(&limit()).unwrap().is_empty());
        for noise in [vec![6, 1], vec![99, 0xe9], vec![0, 1, 0], vec![99, 0, 0], vec![99, 0xe9, 1], vec![6, 0, 0]] {
            input.inject(noise);
        }
        input.inject(if hs35 { vec![99, 0xe9, 0] } else { vec![6, 1, 0] });
        assert!(dev.read(&limit()).unwrap().is_empty());
        input.inject(if hs35 { vec![6, 1, 0] } else { vec![99, 0xe9, 0] });
        input.inject(if hs35 { vec![6, 0, 0] } else { vec![99, 0, 0] });
        assert_eq!(dev.read(&limit()).unwrap(), [flag("volume.up", "Volume up used", true)]);
        assert_eq!(dev.read(&limit()).unwrap(), [flag("volume.up", "Volume up used", false)]);
        input.inject(if hs35 { vec![6, 2, 0] } else { vec![99, 0xea, 0] });
        input.inject(if hs35 { vec![6, 4, 0] } else { vec![99, 0xe2, 0] });
        assert_eq!(
            dev.read(&limit()).unwrap(),
            [
                flag("volume.up", "Volume up used", false),
                flag("volume.down", "Volume down used", true),
                flag("playback.mute", "Playback mute button used", true),
            ]
        );
        assert!(keys.find().unwrap().is_empty());
        assert!(dev.read(&limit()).unwrap().iter().all(|v| v.value == 0.0));
        if hs35 {
            for (bits, id) in
                [(8, "playback.toggle"), (16, "playback.next"), (32, "playback.previous"), (64, "playback.pause"), (128, "playback.stop")]
            {
                input.inject(vec![6, bits, 0]);
                let values = dev.read(&limit()).unwrap();
                let active: Vec<_> = values.iter().filter(|v| v.value == 1.0).map(|v| v.id.as_str()).collect();
                assert_eq!(active, [id]);
            }
        }
        dev.close();
        assert_eq!(input.open_count(), 0);
        let fresh = meter(&family);
        assert!(fresh.read(&limit()).unwrap().is_empty());
        let stop = Stop::new();
        stop.request();
        assert_eq!(fresh.read(&Limit::new(Duration::from_secs(1), &stop)).unwrap_err().fault, Fault::Stopped);
        input.unplug();
        assert!(fresh.read(&limit()).unwrap_err().is_lost());
        assert!(input.reports().is_empty());
    }
}

#[test]
fn consumer_discovery_requires_a_read_only_media_collection_and_decoding_can_be_unavailable() {
    for invalid in [0, 0x1c01, 0x030a, 0xffff] {
        assert!(usb_release(invalid).is_none());
    }
    for pid in [0x0a06, 0x0a87, 0x1b1b, 0x1b1d, 0x2a13] {
        let world = Arc::new(World::new());
        let family = HeadsetFamily::new(world.clone());
        let desc = HidInfo { usage_page: 0x0c, output_len: 0, ..info(pid, "test", 3) };
        for wrong in [
            HidInfo { vendor_id: 0x1234, ..desc.clone() },
            HidInfo { product_id: 0x1234, ..desc.clone() },
            HidInfo { usage_page: 0xff90, ..desc.clone() },
            HidInfo { usage_page: 0xff82, ..desc.clone() },
            HidInfo { usage_page: 0x0b, ..desc.clone() },
            HidInfo { usage: 2, ..desc.clone() },
            HidInfo { input_len: 1, ..desc.clone() },
            HidInfo { input_len: 65, ..desc.clone() },
            HidInfo { output_len: 3, ..desc.clone() },
            HidInfo { feature_len: 1, ..desc.clone() },
        ] {
            let other = world.plug(wrong, InputOnly);
            assert!(meters(&family).is_empty());
            assert_eq!(other.open_count(), 0);
            other.unplug();
        }
        if pid == 0x2a13 {
            let _other = world.plug(HidInfo { interface: Some(3), ..desc.clone() }, InputOnly);
            let _wrong_len = world.plug(HidInfo { input_len: 4, ..desc.clone() }, InputOnly);
            assert!(meters(&family).is_empty());
        }
        let input = world.plug(desc, InputOnly);
        let dev = meter(&family);
        input.inject(vec![6, 1, 0]);
        input.inject(vec![99, 0xe9, 0]);
        assert!(dev.read(&limit()).unwrap().is_empty());
        assert!(input.reports().is_empty());
    }
}

fn event_collection(main: &Plug<Sim>) -> nocue_core::hid::HidInfo {
    nocue_core::hid::HidInfo { path: format!("{}-events", main.info().path), usage: 2, output_len: 0, ..main.info().clone() }
}

#[test]
fn the_hs80_usb_uses_descriptor_firmware_and_passive_microphone_events_only() {
    assert_eq!(classic::usb_version(0x0108).as_deref(), Some("1.08"));
    assert_eq!(classic::usb_version(0x021a).as_deref(), Some("2.26"));
    assert!(classic::usb_version(0).is_none());
    assert!(classic::usb_version(0xffff).is_none());
    let (f, plug) = setup(model(0x0a88));
    let dev = meter(&f);
    assert!(dev.read(&limit()).unwrap().is_empty());
    for report in [vec![0x64, 0, 0x80], vec![0x64, 0, 66, 16, 0], vec![0x65, 2, 0, 16, 0]] {
        plug.inject(report);
        assert!(dev.read(&limit()).unwrap().is_empty());
    }
    for report in [[0x64, 2, 5, 16, 0], [0x64, 0, 0x80, 16, 0], [0x64, 0, 0, 16, 0]] {
        plug.inject(report.to_vec());
        assert_eq!(dev.read(&limit()).unwrap(), [flag("mic.control", "Microphone control used", true)]);
        assert_eq!(dev.read(&limit()).unwrap(), [flag("mic.control", "Microphone control used", false)]);
    }
    assert!(plug.reports().is_empty());
}

#[test]
fn virtuoso_and_se_use_a_separate_listener_and_never_claim_windows_mute() {
    for pid in [0x0a3d, 0x0a3e, 0x0a3f, 0x0a40, 0x0a41, 0x0a42] {
        let world = Arc::new(World::new());
        let (f, plug) = setup_in(model(pid), world.clone());
        let input = world.plug(event_collection(&plug), InputOnly);
        let _rx = model(pid).wireless().then(|| rx(&f));
        let dev = meter(&f);
        assert_eq!(input.open_count(), 1);
        input.inject(padded(&[3, 1, 1, 0x0f], 64));
        assert!(!dev.read(&limit()).unwrap().iter().any(|r| r.id.starts_with("mic")));
        input.inject(padded(&[3, 1, 2, 1], 64));
        let readings = dev.read(&limit()).unwrap();
        assert!(readings.contains(&flag("mic.control", "Microphone control used", true)));
        assert!(!readings.iter().any(|r| r.id == "muted"));
        input.unplug();
        assert!(dev.read(&limit()).unwrap().iter().any(|r| r.id == "battery"));
        dev.close();
        assert_eq!(input.open_count(), 0);
        assert!(input.reports().is_empty());
        assert!(plug.reports().iter().all(|q| q[2] == 2));
    }
}

#[test]
fn passive_wheel_mappings_handle_press_release_duplicates_and_reconnect() {
    use nocue_core::key::{KeyChange, KeyDevice, KeyEvent};
    use std::collections::BTreeSet;
    for (pid, mask) in [(0x0a8f, 2), (0x0a97, 1), (0x2a0f, 1), (0x2a0c, 1), (0x2a1a, 1)] {
        let world = Arc::new(World::new());
        let (f, plug) = setup_in(model(pid), world.clone());
        let keys: &dyn Family<dyn KeyDevice> = &f;
        let _rx = rx(&f);
        assert!(keys.find().unwrap().is_empty());
        let input = world.plug(event_collection(&plug), InputOnly);
        let id = keys.find().unwrap()[0].id.clone();
        assert_eq!(meters(&f)[0].id, id);
        plug.clear();
        let dev = keys.open(&id, &Options::new(), &limit()).unwrap().unwrap();
        assert!(!dev.needs_hands());
        assert_eq!(dev.keys().len(), 1);
        assert_eq!(dev.keys()[0].usual, None);
        assert_eq!(dev.take_keys(&BTreeSet::from(["mute".into()]), &limit()).unwrap_err().fault, Fault::NotAllowed);
        input.inject(padded(&[3, 1, 2, mask], 64));
        let wanted = BTreeSet::from(["wheel.press".into()]);
        dev.take_keys(&wanted, &limit()).unwrap();
        for noise in [
            vec![3, 1, 2, mask],
            padded(&[3, 1, 1, 0xa6], 64),
            padded(&[3, 1, 2, mask ^ 3], 64),
            padded(&[3, 0, 2, mask], 64),
            padded(&[3, 1, 2, 255], 64),
        ] {
            input.inject(noise);
        }
        assert_eq!(dev.next_key(&limit()).unwrap(), None);
        let press = padded(&[3, 1, 2, mask], 64);
        input.inject(press.clone());
        input.inject(press.clone());
        input.inject(padded(&[3, 1, 2, 0], 64));
        for change in [KeyChange::Down, KeyChange::Up] {
            assert_eq!(dev.next_key(&limit()).unwrap(), Some(KeyEvent { key: 0, change }));
        }
        input.inject(press);
        assert_eq!(dev.next_key(&limit()).unwrap().unwrap().change, KeyChange::Down);
        dev.take_keys(&BTreeSet::new(), &limit()).unwrap();
        assert_eq!(dev.next_key(&limit()).unwrap().unwrap().change, KeyChange::Up);
        assert!(plug.reports().is_empty() && input.reports().is_empty());
        _rx.close();
        assert!(dev.next_key(&limit()).unwrap_err().is_lost());
        dev.close();
        assert_eq!(input.open_count(), 0);
    }
}

#[test]
fn no_wheel_listener_without_an_unambiguous_matching_event_interface() {
    use nocue_core::key::KeyDevice;
    let world = Arc::new(World::new());
    let (f, plug) = setup_in(model(0xa97), world.clone());
    let _rx = rx(&f);
    let keys: &dyn Family<dyn KeyDevice> = &f;
    let events = event_collection(&plug);
    for bad in 0..6 {
        let mut desc = events.clone();
        match bad {
            0 => desc.serial = None,
            1 => desc.serial = Some("unknown".into()),
            2 => desc.interface = Some(0),
            3 => desc.usage_page = 1,
            4 => desc.input_len = 3,
            _ => desc.output_len = 64,
        }
        let input = world.plug(desc, InputOnly);
        assert!(keys.find().unwrap().is_empty());
        assert_eq!(input.open_count(), 0);
        input.unplug();
    }
    let _first = world.plug(events.clone(), InputOnly);
    let mut second = events;
    second.path.push('2');
    let _second = world.plug(second, InputOnly);
    assert!(keys.find().unwrap().is_empty());
}

#[test]
fn the_unmuted_light_option_is_local_and_never_hides_the_red_mute_indicator() {
    let (f, plug) = setup(model(0x0a62));
    let dev = light(&f, &enabled());
    plug.clear();
    dev.set_option("mic_unmuted_light", &OptionValue::Switch(false), &limit()).unwrap();
    assert!(plug.reports().is_empty());
    dev.show(&[Rgb::WHITE; 3], &limit()).unwrap();
    assert_eq!(&plug.reports().last().unwrap()[8..17], &[255, 255, 0, 255, 255, 0, 255, 255, 0]);
    lock(&plug.firmware).bragi.main().properties.insert(0x8e, vec![1]);
    dev.show(&[Rgb::WHITE; 3], &limit()).unwrap();
    assert_eq!(&plug.reports().last().unwrap()[8..17], &[255, 255, 255, 255, 255, 0, 255, 255, 0]);
    assert_eq!(lock(&plug.firmware).bragi.main().kept_writes, 0);
}

#[test]
fn void_elite_eq_press_uses_a_private_input_queue_and_never_claims_mute() {
    use nocue_core::key::{KeyChange, KeyDevice, KeyEvent};
    use std::collections::BTreeSet;
    let (f, plug) = setup(model(0x0a55));
    let keys: &dyn Family<dyn KeyDevice> = &f;
    assert!(keys.find().unwrap().is_empty());
    let receiver = rx(&f);
    let meter = meter(&f);
    let id = keys.find().unwrap()[0].id.clone();
    assert_eq!(id, meter.identity().id);
    plug.clear();
    let dev = keys.open(&id, &Options::new(), &limit()).unwrap().unwrap();
    assert_eq!(plug.open_count(), 3);
    assert!(keys.open(&id, &Options::new(), &limit()).is_err());
    assert_eq!(dev.keys()[0].id, "eq.press");
    assert!(dev.take_keys(&BTreeSet::from(["wheel.press".into()]), &limit()).is_err());
    let press = vec![0x64, 1, 0xe4, 0xb1, 5];
    plug.inject(press.clone());
    dev.take_keys(&BTreeSet::from(["eq.press".into()]), &limit()).unwrap();
    for bad in [
        vec![0x64, 1, 90, 0xb1],
        vec![0x64, 1, 90, 0x33, 5],
        vec![0x64, 1, 90, 0xb1, 0],
        vec![0x64, 1, 0xff, 0xb1, 1],
        vec![0x64, 2, 90, 0xb1, 1],
        vec![0x64, 0x80, 90, 0xb1, 1],
        vec![0x64, 3, 90, 0xb1, 1],
        vec![0x66, 1, 90, 0xb1, 1],
    ] {
        plug.inject(bad);
    }
    assert_eq!(dev.next_key(&limit()).unwrap(), None);
    assert!(plug.reports().is_empty());
    plug.inject(press.clone());
    plug.inject(press.clone());
    // Polling the meter discards pending replies on the command handle only.
    assert_eq!(meter.read(&limit()).unwrap()[0], battery(63.));
    let click = Some(KeyEvent { key: 0, change: KeyChange::Clicked });
    assert_eq!(dev.next_key(&limit()).unwrap(), click);
    assert_eq!(dev.next_key(&limit()).unwrap(), None);
    plug.inject(press);
    assert_eq!(dev.next_key(&limit()).unwrap(), click);
    dev.take_keys(&BTreeSet::new(), &limit()).unwrap();
    assert_eq!(dev.next_key(&limit().at_most(Duration::from_millis(1))).unwrap(), None);
    assert_eq!(plug.reports(), [padded(&[0xc9, 0x64], 20)]);
    lock(&plug.firmware).status = [0x64, 0, 0, 0x33, 0];
    receiver.read(&limit()).unwrap();
    assert!(dev.next_key(&limit()).unwrap_err().is_lost());
    dev.close();
    meter.close();
    assert_eq!(plug.open_count(), 1);
}

#[test]
fn xt_sidetone_is_inverted_and_mute_takes_priority_over_profile_restore_and_manual_enable() {
    use OptionValue::Switch;
    for (pid, target) in [(0x0a62, 0), (0x0a64, 1)] {
        let (family, plug) = setup(model(pid));
        let _rx = model(pid).wireless().then(|| rx(&family));
        let set_mic = |value| {
            lock(&plug.firmware).bragi.target(target).properties.insert(0x8e, vec![value]);
        };
        set_mic(1);
        plug.clear();
        let lamp = light(&family, &Options::from([("sidetone".into(), Switch(true))]));
        assert!(lamp.options().iter().any(|o| o.id == "sidetone" && o.value == Switch(false)));
        for status in [1, 2, 255] {
            set_mic(status);
            assert_eq!(lamp.set_option("sidetone", &Switch(true), &limit()).unwrap_err().fault, Fault::NotAllowed);
        }
        set_mic(0);
        plug.fault(Damage::Pass);
        plug.fault(Damage::Pass);
        plug.fault(Damage::Wrong { at: 4, byte: 1 });
        assert_eq!(lamp.set_option("sidetone", &Switch(true), &limit()).unwrap_err().fault, Fault::BadReply);
        assert!(plug.reports().iter().all(|q| q[2] == 2));
        for (on, raw) in [(true, 0), (false, 1)] {
            plug.clear();
            lamp.set_option("sidetone", &Switch(on), &limit()).unwrap();
            let writes: Vec<_> = plug.reports().into_iter().filter(|q| q[2] == 1 && q[3] != 3).collect();
            assert_eq!(writes, [padded(&[2, 8 + target, 1, 0x46, 0, raw], 64)]);
            assert_eq!(lock(&plug.firmware).bragi.target(target).mode, 1);
            assert!(lamp.options().iter().any(|o| o.id == "sidetone" && o.value == Switch(on)));
        }
    }
}

#[test]
fn xt_mute_does_not_save_the_temporary_sidetone_override() {
    let (f, plug) = setup(model(0x0a62));
    lock(&plug.firmware).bragi.main().properties.insert(0x46, vec![0]);
    let lamp = light(&f, &Options::new());
    let dev = meter(&f);
    plug.clear();
    lock(&plug.firmware).bragi.main().properties.extend([(0x8e, vec![1]), (0x46, vec![1])]);
    dev.read(&limit()).unwrap();
    assert!(lamp.options().iter().any(|o| o.id == "sidetone" && o.value == OptionValue::Switch(true)));
    lock(&plug.firmware).bragi.main().properties.insert(0x8e, vec![0]);
    dev.read(&limit()).unwrap();
    assert!(lamp.options().iter().any(|o| o.id == "sidetone" && o.value == OptionValue::Switch(false)));
    assert!(plug.reports().iter().all(|q| q[2] == 2));
}

#[test]
fn xt_button_reports_match_the_source_and_never_override_the_mic_or_charge_status() {
    for (pid, target) in [(0x0a62, 0), (0x0a64, 1)] {
        let world = Arc::new(World::new());
        let (family, plug) = setup_in(model(pid), world.clone());
        let input = world.plug(event_collection(&plug), InputOnly);
        let _rx = model(pid).wireless().then(|| rx(&family));
        let dev = meter(&family);
        lock(&plug.firmware).bragi.target(target).properties.extend([(0x8e, vec![1]), (0x10, vec![3])]);
        for noise in [[3, 1 - target, 2, 1], [3, target, 1, 0x8e], [3, target, 2, 0]] {
            input.inject(padded(&noise, 64));
        }
        assert!(!dev.read(&limit()).unwrap().iter().any(|value| value.id == "mic.control"));
        input.inject(padded(&[3, target, 2, 1], 64));
        input.inject(padded(&[3, target, 2, 0], 64));
        let values = dev.read(&limit()).unwrap();
        assert!(values.contains(&flag("charging", "Charging", false)));
        assert!(values.contains(&flag("battery.full", "Fully charged", true)));
        assert!(values.contains(&flag("muted", "Microphone muted", true)));
        assert!(values.contains(&flag("mic.control", "Microphone control used", true)));
        assert!(dev.read(&limit()).unwrap().contains(&flag("mic.control", "Microphone control used", false)));
        assert!(input.reports().is_empty());
        assert!(plug.reports().iter().all(|q| q[2] == 2));
    }
}

#[test]
fn void_elite_button_activity_is_independent_of_boom_position_and_polling() {
    let (family, plug) = setup(model(0x0a55));
    let receiver = rx(&family);
    let dev = meter(&family);
    for noise in [
        vec![0x64, 2, 1, 0xb1],
        vec![0x64, 2, 0xff, 0xb1, 1],
        vec![0x64, 2, 20, 0x33, 1],
        vec![0x64, 2, 20, 0xb1, 0],
        vec![0x64, 1, 20, 0xb1, 1],
        vec![0x64, 3, 20, 0xb1, 1],
        vec![0x64, 0x80, 20, 0xb1, 1],
    ] {
        plug.inject(noise);
    }
    assert!(!dev.read(&limit()).unwrap().iter().any(|v| v.id == "mic.control"));
    plug.inject(vec![0x64, 2, 20, 0xb1, 1]);
    receiver.read(&limit()).unwrap();
    let readings = dev.read(&limit()).unwrap();
    assert!(readings.contains(&flag("mic.control", "Microphone control used", true)));
    assert!(readings.contains(&flag("muted", "Microphone boom raised", true)));
    assert!(dev.read(&limit()).unwrap().contains(&flag("mic.control", "Microphone control used", false)));
    assert!(plug.reports().iter().all(|q| q[0] == 0xc9));
}

#[test]
fn max_mic_button_is_independent_of_the_mute_reading() {
    let world = Arc::new(World::new());
    let (f, plug) = setup_in(model(0x2a02), world.clone());
    let input = world.plug(event_collection(&plug), InputOnly);
    let _rx = rx(&f);
    let meter = meter(&f);
    input.inject(padded(&[3, 1, 2, 1], 64));
    let values = meter.read(&limit()).unwrap();
    assert!(values.contains(&flag("muted", "Microphone muted", false)));
    assert!(values.contains(&flag("mic.control", "Microphone control used", true)));
    assert!(input.reports().is_empty());
    assert!(plug.reports().iter().all(|q| q[2] == 2 || q[2] == 0x12));
}

#[test]
fn live_brightness_scales_only_requested_frames_and_preserves_mute() {
    let (f, plug) = setup(model(0x0a97));
    let _rx = rx(&f);
    let lamp = light(&f, &Options::from([("live_brightness".into(), OptionValue::Number(50))]));
    assert!(lamp.options().iter().any(|o| o.id == "live_brightness" && !o.is_kept));
    plug.clear();
    let frame = [Rgb::new(10, 20, 30), Rgb::WHITE];
    lamp.show(&frame, &limit()).unwrap();
    assert!(lamp.set_option("live_brightness", &OptionValue::Number(101), &limit()).is_err());
    lamp.set_option("lights", &OptionValue::Switch(true), &limit()).unwrap();
    assert!(plug.reports().is_empty());
    lamp.show(&frame, &limit()).unwrap();
    assert_eq!(&plug.reports().last().unwrap()[10..16], &[5, 10, 15, 128, 128, 128]);
    lock(&plug.firmware).bragi.target(1).properties.insert(0xa6, vec![1]);
    lamp.set_option("live_brightness", &OptionValue::Number(0), &limit()).unwrap();
    lamp.show(&frame, &limit()).unwrap();
    assert_eq!(&plug.reports().last().unwrap()[10..16], &[0, 0, 0, 255, 0, 0]);
    assert_eq!(lock(&plug.firmware).bragi.target(1).kept_writes, 0);
    let (f, _plug) = setup(model(0x0a62));
    let lamp = light(&f, &Options::new());
    assert!(!lamp.options().iter().any(|o| o.id == "live_brightness"));
}
