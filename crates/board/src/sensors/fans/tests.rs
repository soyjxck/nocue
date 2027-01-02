// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Fake {
    text: BTreeMap<&'static str, &'static str>,
    integers: BTreeMap<&'static str, i32>,
    value: Option<f64>,
}

impl Fields for Fake {
    fn text(&self, name: &str) -> Option<String> {
        self.text.get(name).map(|s| (*s).into())
    }

    fn integer(&self, name: &str) -> Option<i32> {
        self.integers.get(name).copied()
    }

    fn real(&self, name: &str) -> Option<f64> {
        assert_eq!(name, "Value");
        self.value
    }
}

fn hp() -> Fake {
    Fake {
        text: BTreeMap::from([("Name", "CPU Fan")]),
        integers: BTreeMap::from([
            ("SensorType", 5),
            ("BaseUnits", 19),
            ("CurrentReading", 12345),
            ("UnitModifier", -1),
            ("OperationalStatus", 2),
        ]),
        value: None,
    }
}

fn monitor() -> Fake {
    Fake {
        text: BTreeMap::from([
            ("Name", "System Fan #2"),
            ("Parent", "/lpc/nct6798d/0"),
            ("Identifier", "/lpc/nct6798d/0/fan/1"),
            ("SensorType", "Fan"),
        ]),
        value: Some(934.5),
        ..Default::default()
    }
}

#[test]
fn firmware_tachometers_require_rpm_units_and_use_the_current_reading_with_its_exponent() {
    let mut fields = hp();
    let header = Provider::Hp.header(&fields).unwrap();
    assert_eq!(header.info, SensorInfo::new("board.hp.cpu-20fan.rpm", "Motherboard CPU Fan", SensorKind::Speed));
    assert_eq!(header.rpm, Some(1234.5));
    fields.integers.insert("UnitModifier", 1);
    fields.integers.insert("CurrentReading", 151);
    assert_eq!(Provider::Hp.header(&fields).unwrap().rpm, Some(1510.0));
    fields.integers.insert("CurrentReading", 0);
    assert_eq!(Provider::Hp.header(&fields).unwrap().rpm, Some(0.0));
    fields.text.insert("CurrentState", "Not Present");
    assert_eq!(Provider::Hp.header(&fields).unwrap().rpm, None);
    fields.text.remove("CurrentState");
    fields.integers.insert("OperationalStatus", 13);
    assert_eq!(Provider::Hp.header(&fields).unwrap().rpm, None);
    for (field, value) in [("SensorType", 2), ("BaseUnits", 18)] {
        let mut invalid = hp();
        invalid.integers.insert(field, value);
        assert!(Provider::Hp.header(&invalid).is_none());
    }
}

#[test]
fn dell_ids_come_from_the_device_even_if_names_match_and_rate_units_are_rejected() {
    let mut fields = hp();
    fields.text.insert("ElementName", "Chassis Fan");
    fields.text.insert("DeviceID", "Root/MainSystemChassis/FanObj:1");
    assert!(Provider::Dell.header(&fields).is_none());
    fields.integers.insert("RateUnits", 1);
    assert!(Provider::Dell.header(&fields).is_none());
    fields.integers.insert("RateUnits", 0);
    let first = Provider::Dell.header(&fields).unwrap();
    assert_eq!(first.rpm, Some(1234.5));
    assert_eq!(first.info.id, "board.dell.root-2fmainsystemchassis-2ffanobj-3a1.rpm");
    fields.text.insert("DeviceID", "Root/MainSystemChassis/FanObj:2");
    let second = Provider::Dell.header(&fields).unwrap();
    assert_eq!(first.info.name, second.info.name);
    assert_ne!(first.info.id, second.info.id);
}

#[test]
fn missing_extreme_or_invalid_firmware_values_do_not_fall_back_to_targets() {
    for (name, bad) in [
        ("CurrentReading", -1),
        ("CurrentReading", 65535),
        ("CurrentReading", 300_001),
        ("CurrentReading", i32::MAX),
        ("UnitModifier", i32::MIN),
        ("UnitModifier", i32::MAX),
    ] {
        let mut fields = hp();
        fields.integers.insert(name, bad);
        assert_eq!(Provider::Hp.header(&fields).unwrap().rpm, None);
        fields.integers.remove(name);
        fields.integers.insert("DesiredSpeed", 900);
        fields.integers.insert("NominalSpeed", 800);
        assert_eq!(Provider::Hp.header(&fields).unwrap().rpm, None);
    }
}

#[test]
fn lenovo_needs_unique_readable_fan_capabilities_and_rejects_placeholder_speeds() {
    let one = LenovoFan::One as i32;
    let two = LenovoFan::Two as i32;
    let enabled = |entries: &[_]| LenovoFan::readable(entries).collect::<Vec<_>>();
    assert_eq!(enabled(&[(two, 3), (one, 7), (0x0403_0003, 7), (0x0101_0001, 7)]), [LenovoFan::One, LenovoFan::Two]);
    for bad in [0, 1, 2, 4, 5, 6, -1, 0xffff, i32::MAX] {
        assert!(enabled(&[(one, bad)]).is_empty());
    }
    assert_eq!(enabled(&[(one, 7), (one, 3), (two, 7)]), [LenovoFan::Two]);
    let fan = LenovoFan::Two.header(1975).unwrap();
    assert_eq!(fan.info.id, "board.lenovo.fan2.rpm");
    assert_eq!(fan.rpm, Some(1975.0));
    assert_eq!(LenovoFan::One.header(0).unwrap().rpm, None);
    for bad in [-1, 25501, i32::MAX] {
        assert!(LenovoFan::One.header(bad).is_none());
    }
}

#[test]
fn monitor_accepts_super_io_and_embedded_controller_fans_only() {
    let mut fields = monitor();
    let header = Provider::Libre.header(&fields).unwrap();
    assert_eq!(header.info.id, "board.lhm.nct6798d.0.fan1.rpm");
    assert_eq!(header.rpm, Some(934.5));
    fields.text.insert("Name", "Rear Exhaust");
    assert_eq!(Provider::Libre.header(&fields).unwrap().info.id, header.info.id);
    fields.text.insert("Parent", "/lpc/it8688e");
    fields.text.insert("Identifier", "/lpc/it8688e/fan/3");
    assert_eq!(Provider::Open.header(&fields).unwrap().info.id, "board.ohm.it8688e.fan3.rpm");
    assert_eq!(lpc_key("/lpc/ec", "/lpc/ec/fan/0").as_deref(), Some("ec.fan0"));
    for (parent, id) in [
        ("/gpu-nvidia/0", "/gpu-nvidia/0/fan/0"),
        ("/controller/0", "/controller/0/fan/0"),
        ("/lpc/x/0", "/lpc/x/1/fan/1"),
        ("/lpc/x/0", "/lpc/x/0/control/0"),
        ("/lpc/x/0", "/lpc/x/0/fan/01"),
        ("/lpc/x/0", "/lpc/x/0/fan/256"),
        ("/lpc/x/0", "/lpc/x/0/fan/0/a"),
        ("/lpc/../0", "/lpc/../0/fan/0"),
    ] {
        assert!(lpc_key(parent, id).is_none());
    }
    fields.text.insert("SensorType", "Control");
    assert!(Provider::Open.header(&fields).is_none());
}

#[test]
fn ambiguous_monitor_zero_and_bad_values_preserve_only_inventory_and_bad_labels_never_escape() {
    let mut fields = monitor();
    for value in [None, Some(0.0), Some(-1.0), Some(f64::NAN), Some(f64::INFINITY), Some(30001.0)] {
        fields.value = value;
        assert_eq!(Provider::Libre.header(&fields).unwrap().rpm, None);
    }
    for bad in ["", " ", "CPU\0Fan", "CPU\nFan", "x\u{202e}pmr", "<Fan>"] {
        fields.text.insert("Name", bad);
        assert!(Provider::Libre.header(&fields).is_none());
    }
    assert!(label(&"x".repeat(97)).is_none());
    assert_ne!(key("SYS-FAN"), key("SYS FAN"));
}

#[test]
fn provider_discovery_retries_and_never_merges_ambiguous_or_reordered_headers() {
    let hp = Provider::Hp.header(&hp()).unwrap();
    let mut rear = hp.clone();
    rear.info.id = "board.hp.rear.rpm".into();
    let mut discovery = Discovery::default();
    let (result, _) = discovery.poll(|p| {
        assert_eq!(p, Provider::Hp);
        Some(vec![rear.clone(), hp.clone(), hp.clone()])
    });
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].info, rear.info);
    let monitor = Provider::Libre.header(&monitor()).unwrap();
    let (result, _) = discovery.poll(|p| match p {
        Provider::Hp => Some(vec![hp.clone(); MAX_ROWS + 1]),
        Provider::Dell | Provider::Lenovo => None,
        Provider::Libre => Some(vec![monitor.clone()]),
        Provider::Open => panic!("already found a provider"),
    });
    assert_eq!(result[0].info, monitor.info);
    assert_eq!(discovery.active, Some(Provider::Libre));
    assert!(discovery.poll(|_| None).0.is_empty());
    assert_eq!(discovery.active, None);
    let (result, _) = discovery.poll(|_| Some(vec![rear.clone(), hp.clone()]));
    assert_eq!([&result[0].info, &result[1].info], [&hp.info, &rear.info]);
}

#[test]
fn empty_scans_back_off_but_new_monitor_installations_are_still_found() {
    let mut discovery = Discovery::default();
    for (round, minutes) in [1, 2, 4, 8, 16, 30, 30].into_iter().enumerate() {
        let mut queried = Vec::new();
        let (_, wait) = discovery.poll(|provider| {
            queried.push(provider);
            None
        });
        assert_eq!(wait, Duration::from_secs(minutes * 60));
        assert_eq!(queried.contains(&Provider::Lenovo), round < 3);
        assert_eq!(queried.contains(&Provider::Hp), round < 3);
        for software in [Provider::Dell, Provider::Libre, Provider::Open] {
            assert!(queried.contains(&software));
        }
    }
    let (headers, wait) = discovery.poll(|provider| Some(vec![provider.header(&monitor())?]));
    assert_eq!((headers.len(), wait), (1, INTERVAL));
    assert_eq!(discovery.active, Some(Provider::Libre));
    assert_eq!(discovery.poll(|_| None).1, Duration::from_secs(60));
}

#[test]
fn stale_reports_provider_loss_and_missing_samples_remove_only_board_values() {
    let (lifetime, _stop) = mpsc::channel();
    let (send, reports) = mpsc::sync_channel(1);
    let mut source = Headers { _lifetime: lifetime, reports, latest: None };
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut values = Values::from([("gpu.fan.rpm".into(), 570.0)]);
    let fan = Provider::Hp.header(&hp()).unwrap();
    send.send((start, vec![fan.clone()])).unwrap();
    source.read_at(&mut values, start);
    assert_eq!(values[&fan.info.id], 1234.5);
    send.send((at(3), vec![Header { rpm: None, ..fan.clone() }])).unwrap();
    source.read_at(&mut values, at(3));
    assert!(!values.contains_key(&fan.info.id));
    assert_eq!(source.sensors(), std::slice::from_ref(&fan.info));
    send.send((at(6), vec![fan.clone()])).unwrap();
    source.read_at(&mut values, at(11));
    assert!(source.sensors().is_empty());
    assert_eq!(values.len(), 1);
    send.send((at(12), vec![fan.clone()])).unwrap();
    source.read_at(&mut values, at(12));
    source.read_at(&mut values, at(17));
    assert!(source.sensors().is_empty());
    assert_eq!(values.len(), 1);
    send.send((at(18), vec![fan])).unwrap();
    source.read_at(&mut values, at(18));
    assert_eq!(values.len(), 2);
    drop(send);
    source.read_at(&mut values, at(19));
    assert_eq!(values, Values::from([("gpu.fan.rpm".into(), 570.0)]));
}

#[test]
fn a_blocked_provider_cannot_block_reads_or_shutdown() {
    let (entered, started) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let mut source = Headers::with_query(move |provider| {
        entered.send(()).unwrap();
        wait.recv().unwrap();
        done.send(()).unwrap();
        Some(vec![provider.header(&hp()).unwrap()])
    })
    .unwrap();
    let timeout = Duration::from_secs(2);
    started.recv_timeout(timeout).unwrap();
    source.read_into(&mut Values::new());
    assert!(source.sensors().is_empty());
    drop(source);
    release.send(()).unwrap();
    finished.recv_timeout(timeout).unwrap();
}
