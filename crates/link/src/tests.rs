// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{
    color::Rgb,
    device::{ChannelKind, CoolerRescue, Duties, Family, Fault, Handback, Which},
    option::{OptionValue, Options},
    sensor::SensorKind,
};
use nocue_fakes::{Bragi, Fault as Trouble, Format, Plug, World, info};
use std::sync::atomic::{AtomicUsize, Ordering};

mod lighting;

type Record<'a> = (u8, u8, &'a str);
fn inventory(items: &[Record<'_>]) -> Vec<u8> {
    let mut data = vec![0x21, 0, items.len() as u8];
    for &(kind, model, id) in items {
        data.extend([0, 0, kind, model, 0, 0, 0, id.len() as u8]);
        data.extend(id.as_bytes());
    }
    data
}
fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(4))
}
fn report(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    out.resize(513, 0);
    out
}

struct Rig {
    hubs: LinkHubs,
    plug: Plug<Bragi>,
    id: String,
}
impl Rig {
    fn new(items: &[Record<'_>]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let world = Arc::new(World::new());
        let n = items.len() + 1;
        let mut fw = Bragi::new(Format::Link, 513);
        let main = fw.main();
        main.allow_external_ports = true;
        main.properties.insert(0x13, vec![4, 1, 144, 2]);
        main.files.insert(0x36, inventory(items));
        main.files.insert(0x20, [vec![15, 0, n as u8], [2, 0, 8, 0].repeat(n)].concat());
        main.files.insert(0x1d, [vec![12, 0, n as u8], [8, 0].repeat(n)].concat());
        main.files.insert(0x1e, [vec![13, 0, n as u8, 0], [1, 7].repeat(n - 1)].concat());
        main.files.insert(0x21, [vec![16, 0, n as u8, 1, 0, 0], [0, 44, 1].repeat(n - 1)].concat());
        main.files.insert(0x17, [vec![37, 0, n as u8, 1, 0, 0], [0, 208, 7].repeat(n - 1)].concat());
        for (i, &(kind, variant, _)) in items.iter().enumerate() {
            if kind == 26 {
                let t = fw.target((i + 1) as u8);
                t.mode = 2;
                let leds = if variant == 1 { 20 } else { 8 };
                t.files.insert(
                    0x40,
                    [vec![0, 0, 0, 0, 8 + leds, 0, 3, 4, b'T', b'e', b's', b't', 12, leds], vec![3; usize::from(leds)]].concat(),
                );
            }
        }
        let plug = world.plug(info(0x0c3f, "hub", 513), fw);
        let mutex = Arc::new(SharedMutex::new(&format!(r"Local\link-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))));
        let hubs = Coolers::new(LinkHub { mutex, settle: Duration::ZERO, refused: Refused::default() }, world);
        let found = hubs.find().unwrap().remove(0);
        assert!(!found.is_tested);
        assert!(plug.reports().is_empty());
        Self { hubs, plug, id: found.id }
    }
    fn open(&self, opts: &Options) -> DeviceResult<Arc<dyn CoolingDevice>> {
        self.hubs.permit(Some(&[(self.id.clone(), true)].into()));
        self.hubs.open(&self.id, opts, &limit())?.ok_or_else(|| DeviceError::lost("Missing test hub."))
    }
    fn connect(&self) -> Arc<dyn CoolingDevice> {
        self.open(&Options::new()).unwrap()
    }
    fn file(&self, id: u16, bytes: Vec<u8>) {
        self.plug.firmware.lock().unwrap().main().files.insert(id, bytes);
    }
}

#[test]
fn every_model_and_variant_is_discovered_and_handed_back() {
    for model in catalog::MODELS {
        for &variant in model.variants {
            let mut records = vec![(model.kind, variant, "device")];
            if model.kind == 6 {
                records.push((17, 2, "pump"));
            }
            let rig = Rig::new(&records);
            let dev = rig.connect();
            assert!(!dev.identity().is_tested);
            assert_eq!(dev.identity().firmware.as_deref(), Some("4.1.656"));
            let reading = dev.read(&limit()).unwrap();
            assert_eq!(reading.channels.len(), dev.channels().len());
            assert_eq!(dev.has_coolant(), reading.coolant.is_some());
            assert!(dev.channels().iter().all(|c| !c.tells_duty && !c.key.contains("device")));
            if let Some(light) = dev.clone().lights() {
                light.show(&vec![Rgb::WHITE; light.led_count()], &limit()).unwrap();
            }
            dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
            dev.close();
            assert_eq!(rig.plug.firmware.lock().unwrap().main().mode, 1);
            assert_eq!(rig.plug.open_count(), 0);
        }
    }
}

#[test]
fn consent_precedes_every_report_even_handback() {
    let rig = Rig::new(&[(1, 0, "fan")]);
    assert_eq!(rig.hubs.open(&rig.id, &Options::new(), &limit()).err().unwrap().fault, Fault::NotAllowed);
    rig.hubs.hand_back(Which::All, &limit());
    assert!(rig.plug.reports().is_empty());
}

#[test]
fn exact_header_and_speed_file_skip_supply_and_unpopulated_slots() {
    let rig = Rig::new(&[(1, 0, "fan"), (0, 0, ""), (17, 2, "pump"), (11, 0, "supply")]);
    let hub = rig.connect();
    let qs = rig.plug.reports();
    for (q, cmd) in qs.iter().zip([
        &[2, 0x13][..],
        &[2, 3],
        &[1, 3, 0, 2],
        &[2, 3],
        &[2, 3],
        &[5, 1, 1, 0x36],
        &[13, 1, 0x36],
        &[8, 1, 0x36],
        &[8, 1, 0x36],
        &[5, 1, 1, 0x36],
        &[5, 1, 1, 0x18],
        &[13, 1, 0x18],
        &[6, 1, 11, 0, 0, 0, 7, 0, 2, 1, 0, 100, 0, 3, 0, 100, 0],
        &[5, 1, 1, 0x18],
        &[5, 1, 1, 0x20],
        &[13, 1, 0x20],
        &[8, 1, 0x20],
        &[5, 1, 1, 0x20],
    ]) {
        assert_eq!(q, &report(&[&[0, 0, 1][..], cmd].concat()));
    }
    assert_eq!(qs.len(), 18);
    assert_eq!(hub.channels().iter().map(|c| c.index).collect::<Vec<_>>(), [1, 3]);
    rig.plug.clear();
    for invalid in [Duties::from([(1, 100), (3, 49)]), [(3, 70)].into(), [(1, 101), (3, 100)].into(), [(1, 30), (3, 60), (4, 100)].into()] {
        assert_eq!(hub.set_duties(&invalid, &limit()).unwrap_err().fault, Fault::NotAllowed);
        assert!(rig.plug.reports().is_empty());
    }
    let held = hub.set_duties(&[(1, 0), (3, 50)].into(), &limit()).unwrap();
    assert_eq!(held, Duties::from([(1, 20), (3, 50)]));
    assert_eq!(rig.plug.firmware.lock().unwrap().main().writes.last().unwrap().1, [7, 0, 2, 1, 0, 20, 0, 3, 0, 50, 0]);
}

fn rails(values: [u16; 3]) -> Vec<u8> {
    let mut reply = vec![0, 0, 3, 0];
    for value in values {
        reply.extend([0, 0]);
        reply.extend(value.to_le_bytes());
    }
    reply
}

#[test]
fn link_supplies_only_report_sensors_even_when_the_fan_is_stopped() {
    for (variant, name) in [(0, "HX1000i"), (1, "HX1200i"), (2, "HX1500i")] {
        let mut items = [(0, 0, ""); 25];
        items[0] = (7, 0, "pump");
        items[24] = (11, variant, "supply");
        let rig = Rig::new(&items);
        {
            let mut fw = rig.plug.firmware.lock().unwrap();
            let psu = fw.target(25);
            psu.mode = 2; // Already answering. The driver must never set this mode.
            psu.files.insert(0x28, rails([3300, 5000, 12000]));
            psu.files.insert(0x29, rails([200, 100, 1000]));
            let tach = fw.main().files.get_mut(&0x17).unwrap();
            tach[79..81].copy_from_slice(&0u16.to_le_bytes());
        }
        let dev = rig.connect();
        let r = dev.read(&limit()).unwrap();
        assert_eq!(r.coolant, Some(30.0));
        assert_eq!(r.probe, None);
        assert_eq!(r.channels.len(), 1);
        assert_eq!(r.channels[0].rpm, Some(2000));
        let sensor = |suffix: &str, kind, value| {
            let m = r.others.iter().find(|m| m.id.ends_with(suffix)).unwrap();
            assert!(m.name.starts_with(name));
            assert!(!m.id.contains("supply"));
            assert_eq!((m.kind, m.value), (kind, value));
        };
        sensor("-temperature", SensorKind::Temperature, 30.0);
        sensor("-fan-rpm", SensorKind::Speed, 0.0);
        sensor("-rail-1-voltage", SensorKind::Voltage, 3.3);
        sensor("-rail-2-current", SensorKind::Current, 1.0);
        sensor("-rail-3-voltage", SensorKind::Voltage, 12.0);
        sensor("-estimated-output", SensorKind::Power, 131.6);
        assert_eq!(r.others.len(), 9);
        assert_eq!(dev.set_duties(&[(1, 80), (25, 60)].into(), &limit()).unwrap_err().fault, Fault::NotAllowed);
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        dev.close();
        let traffic: Vec<_> = rig.plug.reports().into_iter().filter(|q| q[1] != 0).collect();
        let expected: Vec<_> = [0x28, 0x29]
            .into_iter()
            .flat_map(|file| {
                [
                    report(&[0, 25, 1, 5, 1, 1, file]),
                    report(&[0, 25, 1, 13, 1, file]),
                    report(&[0, 25, 1, 8, 1, file]),
                    report(&[0, 25, 1, 5, 1, 1, file]),
                ]
            })
            .collect();
        assert_eq!(traffic, expected);
    }
}

#[test]
fn incomplete_or_invalid_rails_never_hide_cooling_or_invent_power() {
    let rig = Rig::new(&[(7, 0, "pump"), (11, 1, "supply")]);
    let dev = rig.connect();
    let good = rails([3300, 5000, 12000]);
    for (volts, amps) in [
        (vec![0, 0, 4], rails([200, 0, 100])),
        (rails([12000, 5000, 3300]), rails([200, 0, 100])),
        (good.clone(), vec![0, 0, 2, 0, 0, 0, 3, 0]),
        (good.clone(), rails([0, 0, u16::MAX])),
        (good.clone(), good.clone()),
        (good.clone(), rails([200, 100, 0])[..12].to_vec()),
        (good, rails([0, 0, 0])),
    ] {
        {
            let mut fw = rig.plug.firmware.lock().unwrap();
            let psu = fw.target(25);
            psu.mode = 2;
            psu.files.insert(0x28, volts);
            psu.files.insert(0x29, amps);
        }
        let r = dev.read(&limit()).unwrap();
        assert_eq!(r.coolant, Some(30.0));
        assert!(r.broken.is_none());
        assert_eq!(r.others.len(), 2);
        assert!(r.others.iter().any(|m| m.kind == SensorKind::Speed && m.value == 2000.0));
    }
    // The hub may omit the PSU slot entirely or report invalid data there.
    for (n, tail) in [(2, vec![]), (3, vec![1, 1, 0]), (3, vec![0, 255, 255])] {
        rig.file(0x21, [vec![16, 0, n, 1, 0, 0, 0, 44, 1], tail.clone()].concat());
        rig.file(0x17, [vec![37, 0, n, 1, 0, 0, 0, 208, 7], tail].concat());
        let r = dev.read(&limit()).unwrap();
        assert_eq!(r.coolant, Some(30.0));
        assert!(r.others.is_empty());
    }
}

#[test]
fn short_or_lost_optional_replies_keep_the_completed_cooling_sample() {
    for (fault, from_end) in [(Trouble::Short(10), 2), (Trouble::Silent, 2), (Trouble::Unplug, 1)] {
        let rig = Rig::new(&[(7, 0, "pump"), (11, 1, "supply")]);
        {
            let mut fw = rig.plug.firmware.lock().unwrap();
            let psu = fw.target(25);
            psu.mode = 2;
            psu.files.insert(0x28, rails([3300, 5000, 12000]));
            psu.files.insert(0x29, rails([200, 100, 1000]));
        }
        let dev = rig.connect();
        dev.read(&limit()).unwrap();
        rig.plug.clear();
        assert_eq!(dev.read(&limit()).unwrap().others.len(), 9);
        let packets = rig.plug.reports();
        assert_eq!(packets[packets.len() - from_end][1], 25);
        for _ in 0..packets.len() - from_end {
            rig.plug.fault(Trouble::Pass);
        }
        rig.plug.fault(fault);
        let r = dev.read(&limit()).unwrap();
        assert_eq!(r.coolant, Some(30.0));
        assert_eq!(r.channels[0].rpm, Some(2000));
        assert_eq!(r.others.len(), 2);
        assert_eq!(r.broken.as_ref().is_some_and(DeviceError::is_lost), matches!(fault, Trouble::Unplug));
    }
}

#[test]
fn skip_optional_supply_reads_on_urgent_or_ambiguous_samples() {
    let rig = Rig::new(&[(7, 0, "pump"), (11, 2, "supply")]);
    let dev = rig.connect();
    let r = dev.read(&Limit::time_only(Duration::from_millis(200))).unwrap();
    assert_eq!(r.coolant, Some(30.0));
    rig.file(0x21, vec![16, 0, 3, 1, 0, 0, 0, 8, 2, 0, 44, 1]);
    assert_eq!(dev.read(&limit()).unwrap().coolant, Some(52.0));
    rig.file(0x21, vec![16, 0, 3, 1, 0, 0, 1, 0, 0, 0, 44, 1]);
    assert_eq!(dev.read(&limit()).unwrap().coolant, None);
    rig.file(0x21, vec![16, 0, 3, 1, 0, 0, 0, 44, 1, 0, 44, 1]);
    rig.file(0x17, vec![37, 0, 3, 1, 0, 0, 0, 0, 0, 0, 1, 3]);
    assert_eq!(dev.read(&limit()).unwrap().channels[0].rpm, Some(0));
    assert!(rig.plug.reports().iter().all(|q| q[1] == 0));

    let rig = Rig::new(&[(11, 0, "one"), (11, 1, "two")]);
    let read = rig.connect().read(&limit()).unwrap();
    assert_eq!(read.others.len(), 4);
    assert!(rig.plug.reports().iter().all(|q| q[1] == 0));
}

#[test]
fn channel_keys_follow_devices_and_a_moved_pump_never_gets_the_old_fan_duty() {
    let rig = Rig::new(&[(1, 0, "fan"), (7, 0, "pump")]);
    let old = rig.connect();
    let fan = old.channels()[0].key.clone();
    let pump = old.channels()[1].key.clone();
    rig.file(0x36, inventory(&[(7, 0, "pump"), (1, 0, "fan")]));
    rig.plug.clear();
    assert!(old.set_duties(&[(1, 20), (2, 100)].into(), &limit()).unwrap_err().is_lost());
    assert!(!rig.plug.reports().iter().any(|q| q[3] == 6));
    old.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    old.close();
    let new = rig.connect();
    assert_eq!(new.channels()[1].key, fan);
    assert_eq!(new.channels()[0].key, pump);
    assert_eq!(new.channels()[0].kind, ChannelKind::Pump);
}

#[test]
fn a_stopped_hot_pump_at_every_chain_position_cannot_be_mistaken_for_a_fan() {
    for (major, count) in [(1, 14usize), (4, 24)] {
        let ids: Vec<_> = (0..count).map(|n| format!("fan-{n}")).collect();
        for pump in 0..count {
            let mut items: Vec<_> = ids.iter().map(|id| (15, 0, id.as_str())).collect();
            items[pump] = (17, 2, "titan");
            let rig = Rig::new(&items);
            let offset = 3 + 3 * (pump + 1); // The first record belongs to the hub.
            {
                let mut fw = rig.plug.firmware.lock().unwrap();
                let hub = fw.main();
                hub.properties.insert(0x13, vec![major, 1, 0, 0]);
                hub.files.get_mut(&0x21).unwrap()[offset..offset + 3].copy_from_slice(&[0, 88, 2]);
                hub.files.get_mut(&0x17).unwrap()[offset..offset + 3].fill(0);
            }
            let dev = rig.connect();
            let sample = dev.read(&limit()).unwrap();
            assert_eq!(sample.coolant, Some(60.0));
            assert_eq!(sample.channels.len(), count);
            for (slot, channel) in sample.channels.iter().enumerate() {
                assert_eq!(channel.index, slot as u8 + 1);
                assert_eq!(channel.rpm, Some(if slot == pump { 0 } else { 2000 }));
            }
            let key = dev.channels()[pump].key.clone();
            assert_eq!(dev.channels()[pump].kind, ChannelKind::Pump);
            let mut duties: Duties = (1..=count as u8).map(|index| (index, 25)).collect();
            assert_eq!(dev.set_duties(&duties, &limit()).unwrap_err().fault, Fault::NotAllowed);
            duties.insert(pump as u8 + 1, 100);

            // Simulate re-enumeration between the reading and the write. The stale
            // map would now address a pump with the old fan's 25% command.
            let moved = (pump + 1) % count;
            items.swap(pump, moved);
            rig.file(0x36, inventory(&items));
            assert!(dev.set_duties(&duties, &limit()).unwrap_err().is_lost());
            assert_eq!(rig.plug.firmware.lock().unwrap().main().writes.len(), 1);
            dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
            dev.close();
            let reopened = rig.connect();
            assert_eq!(reopened.channels()[moved].key, key);
            assert_eq!(reopened.channels()[moved].kind, ChannelKind::Pump);
            assert_eq!(reopened.set_duties(&duties, &limit()).unwrap_err().fault, Fault::NotAllowed);
            reopened.set_mode(DeviceMode::Onboard, &limit()).unwrap();
            reopened.close();
            let mut fw = rig.plug.firmware.lock().unwrap();
            let hub = fw.main();
            assert_eq!(hub.mode, 1);
            assert_eq!(hub.writes.len(), 2);
            for (file, data) in &hub.writes {
                assert_eq!(*file, 0x18);
                assert_eq!(&data[..3], [7, 0, count as u8]);
                let (commands, trailing) = data[3..].as_chunks::<4>();
                assert!(trailing.is_empty());
                assert!(commands.iter().enumerate().all(|(i, d)| *d == [i as u8 + 1, 0, 100, 0]));
            }
        }
    }
}

#[test]
fn missing_external_probe_never_falls_through_to_another_link_sensor() {
    for kind in [9, 27] {
        let rig = Rig::new(&[(kind, 0, "water"), (kind, 0, "air")]);
        let dev = rig.connect();
        let read = |status| {
            rig.file(0x21, vec![16, 0, 3, 1, 0, 0, status, 164, 1, 0, 240, 0]);
            dev.read(&limit()).unwrap()
        };
        let both = read(0);
        assert_eq!(both.probe, Some(42.0));
        let one = read(1);
        assert_eq!(one.probe, None);
        assert_eq!(one.others, both.others[1..]);
        assert_eq!(one.others[0].value, 24.0);
        assert_eq!(read(0).probe, Some(42.0));
    }
}

#[test]
fn hottest_coolant_probes_zero_pump_and_first_read_is_discarded() {
    let rig = Rig::new(&[(1, 0, "qx"), (17, 2, "titan"), (12, 0, "reservoir"), (9, 1, "probe")]);
    let dev = rig.connect();
    rig.file(0x21, vec![16, 0, 5, 1, 0, 0, 0, 88, 2, 0, 44, 1, 0, 48, 2, 0, 250, 0]);
    rig.file(0x17, vec![37, 0, 5, 1, 0, 0, 0, 208, 7, 0, 0, 0, 0, 8, 7, 1, 0, 0]);
    rig.plug.clear();
    let r = dev.read(&limit()).unwrap();
    assert_eq!(r.coolant, Some(56.0));
    assert_eq!(r.probe, Some(25.0));
    assert!(r.others.iter().any(|m| m.value == 60.0 && m.name.contains("QX")));
    assert_eq!(r.channels[1].rpm, Some(0));
    assert!(r.channels.iter().all(|c| c.duty.is_none()));
    let count = || rig.plug.reports().iter().filter(|q| q[3] == 13 && q[5] == 0x21).count();
    assert_eq!(count(), 2);
    dev.read(&limit()).unwrap();
    assert_eq!(count(), 3);
}

#[test]
fn lcd_ring_inner_leds_are_dark_and_frame_uses_the_exact_length() {
    let rig = Rig::new(&[(17, 5, "pump"), (6, 0, "lcd"), (15, 0, "rx")]);
    let light = rig.connect().lights().unwrap();
    assert_eq!(light.led_count(), 52);
    rig.plug.clear();
    light.show(&[Rgb::WHITE; 52], &limit()).unwrap();
    let mut expected = vec![0, 0, 1, 6, 0, 158, 0, 0, 0, 18, 0];
    expected.extend([255; 48]);
    expected.extend([0; 12]);
    expected.extend([255; 96]);
    assert_eq!(rig.plug.reports(), [report(&[0, 0, 1, 5, 1, 0]), report(&[0, 0, 1, 13, 0, 34]), report(&expected)]);
}

#[test]
fn one_overloaded_port_dims_both_ports_and_continuations_are_508_bytes() {
    let records: Vec<_> = (1..=13).map(|i| (1, 0, format!("fan{i}"))).collect();
    let triplets: Vec<_> = records.iter().map(|(k, m, s)| (*k, *m, s.as_str())).collect();
    let rig = Rig::new(&triplets);
    let lights = rig.connect().lights().unwrap();
    rig.plug.clear();
    lights.show(&vec![Rgb::WHITE; lights.led_count()], &limit()).unwrap();
    let data = rig.plug.reports();
    let mut payload = vec![48, 5, 0, 0, 18, 0];
    payload.extend([84; 1326]);
    for (i, chunk) in payload.chunks(508).enumerate() {
        let bytes = [&[0, 0, 1, if i == 0 { 6 } else { 7 }, 0][..], chunk].concat();
        assert_eq!(data[i + 2], report(&bytes));
    }
    assert_eq!(data.len(), 5);
}

#[test]
fn adapter_option_writes_only_changed_tables_once_and_keeps_neighbours() {
    let rig = Rig::new(&[(1, 0, "a"), (5, 0, "b")]);
    let initial = rig.connect();
    let option = initial.options().remove(0);
    assert!(option.is_kept && option.reopens);
    assert_eq!(rig.plug.firmware.lock().unwrap().main().kept_writes, 0);
    initial.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    initial.close();
    for _ in 0..2 {
        let dev = rig.open(&[(option.id.clone(), OptionValue::Choice("ls430.4".into()))].into()).unwrap();
        assert_eq!(dev.clone().lights().unwrap().led_count(), 34 + 196);
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        dev.close();
    }
    let mut fw = rig.plug.firmware.lock().unwrap();
    assert_eq!(fw.main().kept_writes, 2);
    assert_eq!(fw.main().commits, 1);
    assert_eq!(fw.main().files[&0x1e], [13, 0, 3, 0, 1, 7, 1, 1]);
    assert_eq!(fw.main().files[&0x1d], [12, 0, 3, 8, 0, 8, 0, 196, 0]);
}

#[test]
fn named_case_adapters_preserve_the_existing_layout_until_selected() {
    for (variant, name, choice, command, total, parts) in [
        (
            2,
            "5000T",
            "5000t.1",
            28,
            204,
            &[("top-left", 32), ("front-left", 38), ("bottom-left", 32), ("bottom-right", 32), ("front-right", 38), ("top-right", 32)][..],
        ),
        (1, "9000D", "9000d.1", 1, 22, &[("logo", 4), ("io", 18)][..]),
    ] {
        let rig = Rig::new(&[(1, 0, "before"), (5, variant, "case"), (2, 0, "after")]);
        let initial = rig.connect();
        let port = initial.options().remove(0);
        assert!(port.group.contains(name));
        assert!(initial.clone().lights().is_none());
        assert_eq!(rig.plug.firmware.lock().unwrap().main().kept_writes, 0);
        initial.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        initial.close();

        let mut saved = Options::from([(port.id.clone(), OptionValue::Choice(choice.into()))]);
        let whole = rig.open(&saved).unwrap();
        let zones = whole.options().remove(1);
        assert_eq!(zones.group, port.group);
        assert!(zones.reopens && !zones.is_kept);
        assert_eq!(zones.value, OptionValue::Switch(false));
        let key = port.id.strip_suffix(".lights").unwrap();
        assert_eq!(zones.id, format!("{key}.zones"));
        let light = whole.clone().lights().unwrap();
        assert_eq!(light.zones().len(), 3);
        assert_eq!(light.zones()[1].id, key);
        assert_eq!(light.zones()[1].count, total);
        assert_eq!(light.led_count(), 34 + total + 18);
        whole.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        whole.close();

        saved.insert(zones.id, OptionValue::Switch(true));
        let split = rig.open(&saved).unwrap();
        let light = split.clone().lights().unwrap();
        assert_eq!(light.led_count(), 34 + total + 18);
        assert_eq!(light.zones().len(), parts.len() + 2);
        let mut offset = 34;
        for (zone, &(suffix, size)) in light.zones()[1..].iter().zip(parts) {
            assert_eq!(zone.id, format!("{key}-{suffix}"));
            assert!(zone.name.starts_with(name));
            assert_eq!((zone.offset, zone.count), (offset, size));
            offset += size;
        }
        assert_eq!(light.zones().last().unwrap().offset, 34 + total);
        // With the larger case we pass the 238 LED threshold. Zone boundaries
        // must not reset the per-port power budget or shift the following fan.
        rig.plug.clear();
        light.show(&vec![Rgb::WHITE; light.led_count()], &limit()).unwrap();
        let first = rig.plug.reports().into_iter().find(|q| q[3] == 6).unwrap();
        assert_eq!(first[11], if total == 204 { 168 } else { 255 });
        split.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        split.close();
        let mut fw = rig.plug.firmware.lock().unwrap();
        assert_eq!(fw.main().kept_writes, 2);
        assert_eq!(fw.main().commits, 1);
        assert_eq!(fw.main().files[&0x1e], [13, 0, 4, 0, 1, 7, 1, command, 1, 7]);
        assert_eq!(fw.main().files[&0x1d], [12, 0, 4, 8, 0, 8, 0, total as u8, 0, 8, 0]);
    }
}

#[test]
fn one_hub_can_light_a_case_and_monitor_a_supply_without_any_motor_channels() {
    let mut items = [(0, 0, ""); 25];
    items[0] = (5, 1, "case");
    items[24] = (11, 1, "psu");
    let rig = Rig::new(&items);
    // Only the hub and case have positions in the lighting tables. Address 25 is reserved.
    rig.file(0x1d, vec![12, 0, 2, 0, 0, 0, 0]);
    rig.file(0x1e, vec![13, 0, 2, 0, 0]);
    {
        let mut fw = rig.plug.firmware.lock().unwrap();
        let psu = fw.target(25);
        psu.mode = 2;
        psu.files.insert(0x28, rails([3300, 5000, 12000]));
        psu.files.insert(0x29, rails([200, 100, 1000]));
    }
    let initial = rig.connect();
    let port = initial.options().remove(0).id;
    initial.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    initial.close();
    let zones = format!("{}.zones", port.strip_suffix(".lights").unwrap());
    let saved = Options::from([(port, OptionValue::Choice("9000d.1".into())), (zones, OptionValue::Switch(true))]);
    let hub = rig.open(&saved).unwrap();
    assert!(hub.channels().is_empty());
    let lights = hub.clone().lights().unwrap();
    assert_eq!(lights.zones().iter().map(|z| z.count).collect::<Vec<_>>(), [4, 18]);
    lights.show(&[Rgb::WHITE; 22], &limit()).unwrap();
    let report = hub.read(&limit()).unwrap();
    assert!(report.channels.is_empty() && report.coolant.is_none());
    assert!(report.others.iter().any(|s| s.name == "HX1200i estimated output" && s.value == 131.6));
    assert!(rig.plug.reports().iter().all(|q| !q.starts_with(&[0, 0, 1, 13, 1, 0x18])));
    hub.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    hub.close();
}

#[test]
fn invalid_chains_and_failures_during_setup_go_back_to_onboard() {
    for bad in [
        inventory(&[(1, 0, "same"), (2, 0, "same")]),
        inventory(&[(255, 0, "unknown")]),
        inventory(&[(20, 0, "unsupported")]),
        vec![33, 0, 255],
        vec![33, 0, 1, 0, 0, 1, 0, 0, 0, 0, 100],
    ] {
        let rig = Rig::new(&[(1, 0, "fan")]);
        rig.file(0x36, bad);
        assert!(rig.open(&Options::new()).is_err());
        assert_eq!(rig.plug.firmware.lock().unwrap().main().mode, 1);
    }
    for index in 3..=14 {
        let rig = Rig::new(&[(1, 0, "fan")]);
        rig.plug.firmware.lock().unwrap().reject = Some(index);
        assert!(rig.open(&Options::new()).is_err());
        assert_eq!(rig.plug.firmware.lock().unwrap().main().mode, 1);
        assert_eq!(rig.plug.open_count(), 0);
    }
}

#[test]
fn optional_led_discovery_failures_do_not_abort_full_speed_or_later_control() {
    for index in 15..=18 {
        let rig = Rig::new(&[(1, 0, "fan")]);
        rig.plug.firmware.lock().unwrap().reject = Some(index);
        let dev = rig.connect();
        assert!(dev.clone().lights().is_none());
        assert_eq!(dev.read(&limit()).unwrap().channels[0].rpm, Some(2000));
        dev.set_duties(&[(1, 60)].into(), &limit()).unwrap();
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    }
}

#[test]
fn unmatched_lcd_does_not_cost_either_pump_or_allow_an_ambiguous_frame() {
    let rig = Rig::new(&[(7, 0, "pump1"), (6, 0, "lcd"), (17, 2, "pump2")]);
    let dev = rig.connect();
    assert!(dev.clone().lights().is_none());
    assert_eq!(dev.read(&limit()).unwrap().coolant, Some(30.0));
    assert!(dev.channels().iter().map(|c| (c.index, c.kind)).eq([(1, ChannelKind::Pump), (3, ChannelKind::Pump)]));
    assert_eq!(dev.set_duties(&[(1, 70), (3, 49)].into(), &limit()).unwrap_err().fault, Fault::NotAllowed);
    dev.set_duties(&[(1, 70), (3, 65)].into(), &limit()).unwrap();
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
}

#[test]
fn independent_rescue_and_unplug() {
    let rig = Rig::new(&[(1, 0, "fan")]);
    let dev = rig.connect();
    assert_eq!(rig.hubs.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    assert_eq!(dev.mode(&limit()).unwrap(), DeviceMode::Onboard);
    rig.plug.fault(Trouble::Unplug);
    assert!(dev.mode(&limit()).unwrap_err().is_lost());
}

#[test]
fn chained_duo_needs_confirmation_before_a_fan_can_slow_down() {
    let rig = Rig::new(&[(27, 0, "left"), (27, 0, "right")]);
    let dev = rig.connect();
    let fan = &dev.channels()[0].key;
    let pump = &dev.channels()[1].key;
    assert!(!dev.has_coolant());
    assert!(dev.channels().iter().all(|c| c.kind == ChannelKind::Pump));
    assert!(dev.is_unidentified_port(1) && dev.is_unidentified_port(2));
    assert!(!dev.is_unidentified_port(0) && !dev.is_unidentified_port(255));
    rig.file(0x17, vec![37, 0, 3, 1, 0, 0, 0, 119, 1, 0, 0, 0]);
    assert_eq!(dev.read(&limit()).unwrap().channels[0].rpm, Some(375));
    let duties = Duties::from([(1, 30), (2, 50)]);
    assert_eq!(dev.set_duties(&duties, &limit()).unwrap_err().fault, Fault::NotAllowed);
    let options = [
        (format!("{fan}.kind"), OptionValue::Choice("fan".into())),
        (format!("{pump}.kind"), OptionValue::Choice("invalid".into())),
        (format!("{fan}.lights"), OptionValue::Number(50)),
        (format!("{pump}.lights"), OptionValue::Number(51)),
    ]
    .into();
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    dev.close();
    let dev = rig.open(&options).unwrap();
    assert_eq!(dev.set_duties(&duties, &limit()).unwrap(), duties);
    assert_eq!(dev.channels()[1].kind, ChannelKind::Pump);
    assert!(!dev.is_unidentified_port(1) && dev.is_unidentified_port(2));
    assert!(dev.options().iter().all(|o| o.kind.fits(&o.value) && o.reopens));
    assert_eq!(dev.clone().lights().unwrap().led_count(), 58);
    assert_eq!(rig.plug.firmware.lock().unwrap().main().files[&0x1d], [12, 0, 3, 8, 0, 50, 0, 8, 0]);
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
}

#[test]
fn high_duo_count_is_bounded_and_manual_count_can_be_cleared_explicitly() {
    let rig = Rig::new(&[(27, 0, "duo"), (15, 0, "fan")]);
    rig.file(0x20, vec![15, 0, 3, 2, 0, 0, 0, 2, 0, 60, 0, 2, 0, 8, 0]);
    let dev = rig.connect();
    let key = dev.channels()[0].key.clone();
    assert_eq!(dev.clone().lights().unwrap().led_count(), 58);
    assert_eq!(rig.plug.firmware.lock().unwrap().main().kept_writes, 0);
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    dev.close();
    for (chosen, count, commits) in [(30, 30u8, 1), (0, 50, 2), (0, 50, 2)] {
        let opts =
            [(format!("{key}.lights"), OptionValue::Number(chosen)), (format!("{key}.kind"), OptionValue::Choice("pump".into()))].into();
        let dev = rig.open(&opts).unwrap();
        assert_eq!(dev.clone().lights().unwrap().led_count(), usize::from(count) + 8);
        assert!(!dev.is_unidentified_port(1));
        assert_eq!(dev.channels()[0].kind, ChannelKind::Pump);
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        dev.close();
        let mut fw = rig.plug.firmware.lock().unwrap();
        assert_eq!(fw.main().files[&0x1e], [13, 0, 3, 0, 1, u8::from(chosen != 0), 1, 7]);
        assert_eq!(fw.main().files[&0x1d], [12, 0, 3, 8, 0, count, 0, 8, 0]);
        assert_eq!(fw.main().commits, commits);
    }
}

#[test]
fn missing_loop_temperature_or_invalid_validity_flags_are_never_healthy() {
    let rig = Rig::new(&[(17, 2, "pump"), (25, 0, "loop")]);
    let dev = rig.connect();
    rig.file(0x21, vec![16, 0, 3, 1, 0, 0, 0, 88, 2, 0, 232, 3]);
    rig.file(0x17, vec![37, 0, 3, 0, 0, 0, 0, 208, 7, 0, 208, 7]);
    let r = dev.read(&limit()).unwrap();
    assert_eq!(r.coolant, None);
    assert!(r.others.iter().any(|m| m.value == 60.0));
    assert!(r.channels.iter().all(|c| c.rpm.is_none()));
    rig.file(0x21, vec![16, 0, 3, 2, 0, 0, 0, 88, 2, 0, 44, 1]);
    assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
    rig.file(0x17, vec![37, 0, 3, 1, 0, 0, 0, 208, 7, 0, 255, 255]);
    let r = dev.read(&limit()).unwrap();
    assert_eq!(r.coolant, None);
    assert_eq!(r.channels[0].rpm, Some(2000));
    assert_eq!(r.channels[1].rpm, None);
}

#[test]
fn oversized_or_malformed_v2_descriptors_keep_the_catalog_role_and_lighting() {
    for data in [vec![0, 0, 0, 0, 255, 255], vec![0, 0, 0, 0, 3, 0, 3, 1, 255], vec![0, 0, 0, 0, 5, 0, 3, 1, 65, 12, 5]] {
        let rig = Rig::new(&[(26, 1, "pump")]);
        rig.plug.firmware.lock().unwrap().target(1).files.insert(0x40, data);
        let dev = rig.connect();
        assert_eq!(dev.channels()[0].kind, ChannelKind::Pump);
        assert_eq!(dev.channels()[0].name, "LINK AIO pump");
        assert_eq!(dev.clone().lights().unwrap().led_count(), 20);
        assert_eq!(dev.read(&limit()).unwrap().coolant, Some(30.0));
        let mut fw = rig.plug.firmware.lock().unwrap();
        assert_eq!(fw.main().writes, [(0x18, vec![7, 0, 1, 1, 0, 100, 0])]);
        assert_eq!(fw.main().mode, 2);
    }
}

#[test]
fn old_firmware_and_split_inventories() {
    let long_id = "a".repeat(238);
    let data = [
        (1, 0, long_id.as_str()),
        (1, 0, "b"),
        (1, 0, "c"),
        (1, 0, "d"),
        (1, 0, "e"),
        (1, 0, "f"),
        (1, 0, "g"),
        (1, 0, "h"),
        (1, 0, "i"),
        (1, 0, "j"),
        (1, 0, "k"),
        (1, 0, "l"),
        (1, 0, "m"),
        (1, 0, "n"),
    ];
    let rig = Rig::new(&data);
    rig.plug.firmware.lock().unwrap().main().properties.insert(0x13, vec![1, 4, 0, 0]);
    let dev = rig.connect();
    let lights = dev.clone().lights().unwrap();
    lights.show(&vec![Rgb::WHITE; 14 * 34], &limit()).unwrap();
    let mut fw = rig.plug.firmware.lock().unwrap();
    assert!(fw.main().writes.last().unwrap().1[2..].iter().all(|&v| v == 168));
    drop(fw);
    let longer = "z".repeat(255);
    rig.file(0x36, inventory(&[(1, 0, &long_id), (7, 0, &longer), (15, 0, "last")]));
    assert!(dev.read(&limit()).unwrap_err().is_lost());
    dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    dev.close();
    let new = rig.connect();
    assert_eq!(new.channels().len(), 3);
    assert_eq!(new.channels()[1].kind, ChannelKind::Pump);
}

#[test]
fn all_adapter_choices_are_valid_and_the_default_never_underestimates_power() {
    use nocue_core::option::OptionKind;
    let rig = Rig::new(&[(5, 1, "adapter"), (1, 0, "fan")]);
    let first = rig.connect();
    let opt = first.options().remove(0);
    assert!(first.clone().lights().is_none());
    first.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    first.close();
    let bad = rig.open(&[(opt.id.clone(), OptionValue::Choice("qx.7".into()))].into()).unwrap();
    assert!(bad.clone().lights().is_none());
    bad.set_mode(DeviceMode::Onboard, &limit()).unwrap();
    bad.close();
    assert_eq!(rig.plug.firmware.lock().unwrap().main().kept_writes, 0);
    let OptionKind::Choice(choices) = opt.kind else { panic!("Expected a choice") };
    for choice in choices {
        let id = choice.id;
        let dev = rig.open(&[(opt.id.clone(), OptionValue::Choice(id.clone()))].into()).unwrap();
        let lights = dev.clone().lights();
        match id.as_str() {
            "auto" => assert!(lights.is_none()),
            "none" => assert_eq!(lights.unwrap().led_count(), 34),
            _ => assert!((35..=238).contains(&lights.unwrap().led_count())),
        }
        dev.set_mode(DeviceMode::Onboard, &limit()).unwrap();
        dev.close();
    }
}

#[test]
fn link_measurements_read_both_packets_and_keep_a_hot_sample_if_the_next_one_is_lost() {
    let rig = Rig::new(&[(7, 2, "pump")]);
    let hub = rig.connect();
    hub.read(&limit()).unwrap();
    rig.plug.clear();
    hub.read(&limit()).unwrap();
    let q = rig.plug.reports();
    let commands: Vec<_> = q.iter().filter(|p| p[3] == 8).map(|p| p[5]).collect();
    assert_eq!(commands, [0x36, 0x36, 0x21, 0x21, 0x17, 0x17]);
    let offset = q.iter().position(|p| p[3..6] == [8, 1, 0x21]).unwrap();
    rig.file(0x21, vec![16, 0, 2, 1, 0, 0, 0, 88, 2]);
    for _ in 0..offset {
        rig.plug.fault(Trouble::Pass);
    }
    rig.plug.fault(Trouble::UnplugAfterRead);
    let sample = hub.read(&limit()).unwrap();
    assert_eq!(sample.coolant, Some(60.0));
    assert!(sample.broken.unwrap().is_lost());
    assert_eq!(sample.channels[0].rpm, None);
}

#[test]
fn rescue_ledger_remembers_when_the_first_handback_failed() {
    let rig = Rig::new(&[(17, 0, "pump")]);
    let hub = rig.connect();
    {
        let mut fw = rig.plug.firmware.lock().unwrap();
        fw.reject = Some(fw.commands + 2);
    }
    assert_eq!(rig.hubs.hand_back(Which::All, &limit()), Handback::Failed);
    rig.plug.clear();
    assert_eq!(rig.hubs.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    let mode = report(&[0, 0, 1, 2, 3]);
    assert_eq!(rig.plug.reports(), [report(&[0, 0, 1, 1, 3, 0, 1]), mode.clone(), mode]);
    assert_eq!(hub.mode(&limit()).unwrap(), DeviceMode::Onboard);
    hub.close();
}
