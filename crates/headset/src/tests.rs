// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::model::MODELS;
use nocue_core::{
    device::{Family, Found},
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
    mode: u8,
    stop: Option<(u8, Stop)>,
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
                2 if matches!(q[3], 2 | 3 | 0xd..=0x10 | 0x12 | 0x46 | 0x47 | 0xa6 | 0x8e | 0xd1..=0xd4) => 4,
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
            return self.bragi.report(q, now);
        }
        assert_eq!(q.len(), 20);
        match q[0] {
            0xc9 => {
                assert!(q[2..].iter().all(|v| *v == 0));
                match q[1] {
                    0x64 => vec![self.status.to_vec()],
                    0x65 => vec![vec![0x65, self.mode, 0, 0, 0]],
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
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let world = Arc::new(World::new());
    let mut desc = info(m.usb, "test", 64);
    desc.interface = Some(m.interface);
    desc.usage_page = m.page();
    if !m.bragi() {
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
    let plug = world.plug(desc, Sim { model: m, bragi, target, status, mode: 0, stop: None, lit: true });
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
        vec![battery(63.), flag("charging", "Charging", true), flag("muted", "Microphone muted", true)]
    );
    lock(&plug.firmware).status = [0x64, 0, 101, 177, 4];
    assert_eq!(dev.read(&limit()).unwrap(), vec![flag("charging", "Charging", false), flag("muted", "Microphone muted", false)]);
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
    lamp.close();
    assert!(lock(&plug.firmware).lit);
    let colors = [Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)];
    assert_eq!(classic::rgb(&colors), [0xcb, 6, 0x1c, 1, 0x1d, 4, 0x16, 2, 0x18, 5, 0x17, 3, 0x19, 6]);
    assert_eq!(classic::rgb(&colors[..1]), [0xcb, 3, 0x1c, 1, 0x16, 2, 0x17, 3]);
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
        assert_eq!(plug.open_count(), 1);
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

#[test]
fn receiver_tracks_sleep_wake_close_and_wrong_children() {
    let (f, plug) = setup(model(0x0a64));
    lock(&plug.firmware).bragi.target(1).silent = true;
    let receiver = rx(&f);
    assert!(meters(&f).is_empty());
    {
        let mut sim = lock(&plug.firmware);
        sim.bragi.target(1).silent = false;
        sim.bragi.target(1).properties.insert(0x12, vec![1, 2]);
    }
    receiver.read(&limit()).unwrap();
    assert!(meters(&f).is_empty());
    lock(&plug.firmware).bragi.target(1).properties.insert(0x12, vec![0x62, 0x0a]);
    receiver.read(&limit()).unwrap();
    let dev = meter(&f);
    lock(&plug.firmware).bragi.target(1).silent = true;
    receiver.read(&limit()).unwrap();
    assert!(lights(&f).is_empty());
    lock(&plug.firmware).bragi.target(1).silent = false;
    receiver.read(&limit()).unwrap();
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
