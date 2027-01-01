// SPDX-License-Identifier: GPL-3.0-or-later
//! The host-side contract is checked independently of the packet checker.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Barrier, atomic::Ordering::Relaxed},
    thread,
};

use super::{
    models::{Kind, Model},
    transport::{Bus, Random, Stage, asetek::Usb},
    watch::{Lane, OPENS, Slot, id, safe},
};
use nocue_core::{
    color::Rgb,
    config::CurvePoint,
    cooling::OwnRule,
    device::*,
    hid::HidSystem,
    key::KeyDevice,
    option::{OptionKind, OptionValue, Options},
    sensor::SensorKind,
};

const IO: u64 = 180;
const OPEN: u64 = 1500;

enum Role {
    Cooler(Arc<dyn CoolingDevice>),
    Lights(Arc<dyn LightingDevice>),
    Keys(Arc<dyn KeyDevice>),
    Meter(Arc<dyn MeterDevice>),
    Screen(Arc<dyn ScreenDevice>),
}

impl Role {
    fn device(&self) -> &dyn Device {
        match self {
            Self::Cooler(d) => d.as_ref(),
            Self::Lights(d) => d.as_ref(),
            Self::Keys(d) => d.as_ref(),
            Self::Meter(d) => d.as_ref(),
            Self::Screen(d) => d.as_ref(),
        }
    }

    fn use_device(&self, l: &Lane<'_>, rng: &mut Random, peer: bool, bus: &Bus) {
        let d = self.device();
        id(&d.identity().id);
        let opts = l.timed("options", IO, |_| d.options());
        if !opts.is_empty() {
            for option in &opts {
                id(&option.id);
            }
            let o = &opts[rng.index(opts.len())];
            let value = match &o.kind {
                OptionKind::Switch => OptionValue::Switch(!matches!(o.value, OptionValue::Switch(true))),
                OptionKind::Choice(c) if !c.is_empty() => OptionValue::Choice(c[rng.index(c.len())].id.clone()),
                OptionKind::Number { min, max, .. } => OptionValue::Number(if peer { *min } else { *max }),
                OptionKind::Color => OptionValue::Color(colour(rng)),
                _ => o.usual.clone(),
            };
            l.call("set option", IO, |t| d.set_option(&o.id, &value, t));
            l.call("bad option", IO, |t| d.set_option(&o.id, &OptionValue::Number(i32::MIN), t));
        }
        match self {
            Self::Cooler(d) => cool(l, &**d, rng, peer),
            Self::Lights(d) => lights(l, &**d, rng),
            Self::Meter(d) => {
                if let Some(read) = l.call("meter read", IO, |t| d.read(t)) {
                    measurements(&read);
                    if l.model.consumer_report().is_some() {
                        check_media_values(&read);
                    }
                }
            }
            Self::Keys(d) => {
                let keys = d.keys();
                let mut take = BTreeSet::new();
                for key in keys {
                    id(&key.id);
                    if rng.next() & 1 == 1 {
                        take.insert(key.id.clone());
                    }
                }
                if l.call("take keys", IO, |t| d.take_keys(&take, t)).is_some() {
                    bus.key_events();
                }
                if let Some(Some(event)) = l.call("next key", 4, |t| d.next_key(t)) {
                    assert!(event.key < keys.len(), "key index outside declared map");
                }
                l.call("return keys", IO, |t| d.take_keys(&BTreeSet::new(), t));
            }
            Self::Screen(d) => {
                let (w, h) = d.size();
                assert!(w > 0 && h > 0 && d.max_fps() > 0);
                let mut frame = vec![0; 1016 + rng.index(3050)];
                rng.fill(&mut frame);
                l.call("bad JPEG", IO, |t| d.show_jpeg(&frame, t));
                frame[..2].copy_from_slice(&[255, 216]);
                frame.last_chunk_mut::<2>().unwrap().copy_from_slice(&[255, 217]);
                l.call("screen frame", IO, |t| d.show_jpeg(&frame, t));
                l.call("brightness", IO, |t| d.set_brightness(if peer { 255 } else { 75 }, t));
            }
        }
    }

    fn release(&self, l: &Lane<'_>) {
        match self {
            Self::Screen(d) => {
                l.call("screen release", IO, |t| d.release(t));
            }
            Self::Lights(d) => {
                l.call("lighting release", IO, |t| d.release(t));
            }
            _ => {}
        }
    }
}

fn colour(rng: &mut Random) -> Rgb {
    let [r, g, b, ..] = rng.next().to_le_bytes();
    Rgb::new(r, g, b)
}
fn measurements(read: &[Measured]) {
    for item in read {
        id(&item.id);
        assert!(item.value.is_finite());
    }
}

const MEDIA: [&str; 8] = [
    "volume.up",
    "volume.down",
    "playback.mute",
    "playback.toggle",
    "playback.next",
    "playback.previous",
    "playback.pause",
    "playback.stop",
];

fn check_media_values(read: &[Measured]) {
    let mut seen = BTreeSet::new();
    for item in read {
        assert!(MEDIA.contains(&item.id.as_str()) && seen.insert(&item.id));
        assert_eq!(item.kind, SensorKind::Switch);
        assert!(matches!(item.value, 0.0 | 1.0));
    }
}

fn check_media(l: &Lane<'_>, bus: &Bus, devices: &[Role], report: u8) {
    let [Role::Meter(meter)] = devices else { panic!("expected one passive meter for {:04x}", l.model.pid) };
    assert!(meter.options().is_empty() && meter.identity().id.starts_with("headset:"));
    assert_eq!(meter.identity().firmware.as_deref(), Some("USB 1.23"));
    let input = bus.media.as_ref().unwrap();
    if l.stage == Stage::Clean {
        let read = || {
            let values = l.call("media activity", IO, |t| meter.read(t)).unwrap();
            check_media_values(&values);
            values
        };
        assert!(read().is_empty());
        for noise in [vec![report, 0xff], vec![report ^ 1, 0xff, 0], vec![report, 0xff, 0xff], vec![report, 0xff, 1], vec![report, 0, 0]] {
            input.inject(noise);
        }
        assert!(read().is_empty(), "malformed, unknown or idle report generated activity");
        // Each press and its release arrive in one polling interval. An unseen
        // control should remain absent until it has produced its own event.
        for (index, id) in MEDIA.iter().enumerate() {
            let bit = if l.model.pid == 0x2a13 { index } else { 7 - index };
            input.inject(vec![report, 1 << bit, 0]);
            input.inject(vec![report, 0, 0]);
            let values = read();
            assert_eq!(values.len(), index + 1);
            let active: Vec<_> = values.iter().filter(|v| v.value == 1.0).map(|v| v.id.as_str()).collect();
            assert_eq!(active, [*id]);
        }
        let idle = read();
        assert_eq!(idle.len(), MEDIA.len());
        assert!(idle.iter().all(|v| v.value == 0.0));
    }
    let mut rng = Random(l.seed);
    for _ in 0..12 {
        input.inject(vec![report, rng.next() as u8, 0]);
        input.inject(vec![report, 0, 0]);
    }
}

fn lights(l: &Lane<'_>, d: &dyn LightingDevice, rng: &mut Random) {
    let n = d.led_count();
    assert!(n <= 65535 && d.max_fps() > 0);
    let mut ids = BTreeSet::new();
    let mut occupied = vec![false; n];
    for z in d.zones() {
        id(&z.id);
        assert!(ids.insert(&z.id));
        assert!(z.count > 0 && z.offset.checked_add(z.count).is_some_and(|end| end <= n), "zone exceeds frame");
        assert_eq!(z.places.len(), if z.shape == LedShape::Field { z.count } else { 0 });
        for taken in &mut occupied[z.offset..z.offset + z.count] {
            assert!(!*taken);
            *taken = true;
        }
    }
    let mut frame: Vec<_> = (0..n).map(|_| colour(rng)).collect();
    l.call("show", IO, |t| d.show(&frame, t));
    frame.push(Rgb::WHITE);
    l.call("wrong length frame", IO, |t| d.show(&frame, t));
}

fn cool(l: &Lane<'_>, d: &dyn CoolingDevice, rng: &mut Random, peer: bool) {
    let channels = d.channels();
    let mut keys = BTreeSet::new();
    let mut duties = Duties::new();
    for ch in channels {
        id(&ch.key);
        assert!(keys.insert(&ch.key));
        let min = if ch.kind == ChannelKind::Pump { 50 } else { 0 };
        assert!(duties.insert(ch.index, min + rng.index(101 - min as usize) as u8).is_none());
    }
    l.call("mode", IO, |t| d.mode(t));
    if !peer {
        l.call("software mode", IO, |t| d.set_mode(DeviceMode::Software, t));
    }
    if let Some(held) = l.call("duties", IO, |t| d.set_duties(&duties, t)) {
        assert_eq!(held.len(), duties.len());
        for (index, value) in held {
            assert!((duties[&index]..=100).contains(&value));
        }
    }
    if let Some(first) = channels.first() {
        let mut bad = duties.clone();
        bad.remove(&first.index);
        assert!(l.call("missing duty", IO, |t| d.set_duties(&bad, t)).is_none());
        bad.insert(first.index, 255);
        assert!(l.call("excess duty", IO, |t| d.set_duties(&bad, t)).is_none());
        if let Some(pump) = channels.iter().find(|ch| ch.kind == ChannelKind::Pump) {
            let mut bad = duties.clone();
            bad.insert(pump.index, 49);
            assert!(l.call("low pump", IO, |t| d.set_duties(&bad, t)).is_none());
        }
    }
    if let Some(read) = l.call("cooling read", IO, |t| d.read(t)) {
        assert!(read.coolant.is_none_or(|v| (1.0..=99.0).contains(&v)));
        assert!(read.probe.is_none_or(f64::is_finite));
        let mut seen = BTreeSet::new();
        for ch in read.channels {
            assert!(seen.insert(ch.index) && duties.contains_key(&ch.index));
            assert!(ch.duty.is_none_or(|pct| pct <= 100));
        }
        measurements(&read.others);
        if let Some(e) = read.broken {
            safe(&e.message);
        }
    }
    if let Some(own) = d.self_driving() {
        let abilities = own.abilities();
        let mut rules = BTreeMap::new();
        for ch in channels {
            let rule = if abilities.steps.contains_key(&ch.index) {
                OwnRule::Fixed(100)
            } else {
                OwnRule::Curve(vec![CurvePoint { temperature: 25.0, percent: 60 }, CurvePoint { temperature: 55.0, percent: 100 }])
            };
            rules.insert(ch.index, rule);
        }
        l.call("rules", IO, |t| own.set_rules(&rules, t));
        if let Some(ch) = channels.first() {
            rules.insert(ch.index, OwnRule::Fixed(255));
            assert!(l.call("bad rules", IO, |t| own.set_rules(&rules, t)).is_none());
        }
    }
    if peer {
        l.call("onboard mode", IO, |t| d.set_mode(DeviceMode::Onboard, t));
    }
}

fn discover<T: Device + ?Sized>(
    l: &Lane<'_>,
    family: &dyn Family<T>,
    opts: &Options,
    wrap: fn(Arc<T>) -> Role,
    devices: &mut Vec<Role>,
    rescue: Option<&dyn CoolerRescue>,
) {
    let found = l.call("find", IO, |_| family.find()).unwrap_or_default();
    let mut unique = BTreeSet::new();
    for f in found {
        id(&f.id);
        if let Some(parent) = &f.parent {
            id(parent);
        }
        assert!(unique.insert(f.id.clone()));
        if devices.iter().any(|role| role.device().identity().id == f.id && matches!(role, Role::Meter(_))) && f.id.starts_with("receiver:")
        {
            continue;
        }
        if let Some(manager) = rescue {
            let permissions = [(f.id.clone(), true)].into();
            if l.stage == Stage::Running {
                let pending = [f.id.clone()].into();
                l.timed("recover", IO, |_| manager.recover(&pending));
            }
            l.timed("permit", IO, |_| manager.permit(Some(&permissions)));
        }
        let open = |who: &Lane<'_>| who.call("open", OPEN, |t| family.open(&f.id, opts, t)).flatten();
        let opened = if l.stage == Stage::Open {
            let other = Lane { slot: l.other, other: l.slot, ..*l };
            let start = Barrier::new(2);
            thread::scope(|scope| {
                let peer = scope.spawn(|| {
                    start.wait();
                    for item in other.call("rescan", IO, |_| family.find()).unwrap_or_default() {
                        id(&item.id);
                    }
                    open(&other)
                });
                start.wait();
                let first = open(l);
                let second = peer.join().unwrap();
                match (first, second) {
                    (Some(d), Some(duplicate)) => {
                        assert_eq!(duplicate.identity().id, f.id);
                        OPENS.fetch_add(1, Relaxed);
                        other.timed("duplicate close", IO, |_| duplicate.close());
                        Some(d)
                    }
                    (one, two) => one.or(two),
                }
            })
        } else {
            open(l)
        };
        if l.stage == Stage::Clean && !l.model.gated {
            assert!(opened.is_some(), "clean discovery failed to open {} for {:?} {:04x}", family.name(), l.model.kind, l.model.pid);
        }
        if let Some(d) = opened {
            assert_eq!(d.identity().id, f.id);
            OPENS.fetch_add(1, Relaxed);
            devices.push(wrap(d));
        }
    }
}

fn configure(l: &Lane<'_>) -> Options {
    let mut opts = Options::new();
    if matches!(l.model.kind, Kind::Node | Kind::Pro) {
        let mut rng = Random(l.seed);
        for port in 1..=2 {
            let kind = ["ql", "hd", "ll", "strip"][rng.index(4)];
            opts.insert(format!("port{port}.kind"), OptionValue::Choice(kind.into()));
            opts.insert(format!("port{port}.count"), OptionValue::Number(1 + rng.index(3) as i32));
        }
        opts.insert("fan2.kind".into(), OptionValue::Choice("pump".into()));
    }
    if matches!(l.model.pid, 0x0c2a | 0x0c56) {
        opts.insert("port1.kind".into(), OptionValue::Choice("fan".into()));
        opts.insert("port2.kind".into(), OptionValue::Choice("pump".into()));
    }
    if l.model.kind == Kind::Scuf {
        // A backed-up or expired token must never authorize a newly connected controller.
        opts.insert("scuf.control".into(), OptionValue::Choice("allow.1234567890abcdef".into()));
    }
    if l.stage != Stage::Clean {
        let mut rng = Random(l.seed);
        for name in ["stage", "dpi", "sleep", "polling", "lighting", "brightness", "port1", "fan1.kind", "response", "snap", "unknown"] {
            let value = match rng.index(5) {
                0 => OptionValue::Choice("fan".into()),
                1 => OptionValue::Switch(true),
                2 => OptionValue::Number(i32::MAX),
                3 => OptionValue::Number(rng.next() as i32),
                _ => OptionValue::Color(colour(&mut rng)),
            };
            opts.insert(name.into(), value);
        }
    }
    opts
}

trait CoolerFamily: Family<dyn CoolingDevice> + CoolerRescue {}
impl<T: Family<dyn CoolingDevice> + CoolerRescue> CoolerFamily for T {}

fn asetek(l: &Lane<'_>, bus: &Bus, opts: &Options) -> Box<dyn CoolerFamily> {
    let usb = Arc::new(Usb::new(bus));
    let family = nocue_hydro::AsetekCoolers::new(usb.clone());
    let found = l.call("USB discovery", IO, |_| family.find()).unwrap();
    assert_eq!(found.len(), 1);
    let cooler = &found[0];
    assert!(!cooler.is_tested);
    assert!(cooler.id.starts_with("asetek-cooling:"));
    let old = cooler.id.replacen("asetek-cooling:", "asetek:", 1);
    family.permit(Some(&[(old, true)].into()));
    let denied = l.timed("old meter permit", IO, |t| family.open(&cooler.id, opts, t));
    assert!(matches!(denied, Err(e) if e.fault == Fault::NotAllowed));
    usb.permit();
    Box::new(family)
}

fn check_asetek(l: &Lane<'_>, d: &dyn CoolingDevice) {
    let own = d.self_driving().unwrap();
    let fans = match l.model.pid {
        0x0c12 => 3,
        0x0c13 | 0x0c15 => 2,
        _ => 1,
    };
    let mut profile = BTreeMap::from([(0, OwnRule::Fixed(75))]);
    for fan in 1..=fans {
        profile.insert(fan, OwnRule::Curve(vec![CurvePoint::new(25.0, 40), CurvePoint::new(55.0, 100)]));
    }
    assert!(l.call("coolant profile", IO, |t| own.set_rules(&profile, t)).is_some());
    let read = l.call("bulk readings", IO, |t| d.read(t)).unwrap();
    assert_eq!(read.coolant, Some(34.5));
    assert!(read.broken.is_none());
    assert_eq!(read.channels.len(), usize::from(fans) + 1);
    assert!(read.channels.iter().all(|ch| ch.rpm == Some(if ch.index == 0 { 2200 } else { 1200 })));
}

pub fn exercise(model: Model, seed: u64, stage: Stage, slots: &[Slot; 2]) {
    let lane = |i| Lane { model, seed, stage, slot: &slots[i], other: &slots[1 - i] };
    let l = lane(0);
    let bus = Bus::new(model, seed, stage);
    let hid: Arc<dyn HidSystem> = bus.clone();
    let opts = configure(&l);
    let mut devices = Vec::new();
    let manager: Option<Box<dyn CoolerFamily>> = match model.kind {
        Kind::Core => Some(Box::new(nocue_cooler::commander_cores(hid.clone()))),
        Kind::Link => Some(Box::new(nocue_link::link_hubs(hid.clone()))),
        Kind::Hydro => Some(Box::new(nocue_hydro::hydros(hid.clone()))),
        Kind::Asetek => Some(asetek(&l, &bus, &opts)),
        Kind::Pro => Some(Box::new(nocue_nodes::commander_pros(hid.clone()))),
        _ => None,
    };
    let mut scan = |family: &dyn Family<dyn LightingDevice>| discover(&l, family, &opts, Role::Lights, &mut devices, None);
    // Keep the family alive while its roles share a physical connection.
    let (lcd, heads, legacy, peripheral, scuf);
    match model.kind {
        Kind::Node => scan(&nocue_nodes::LightingNodes::new(hid)),
        Kind::Psu => discover(&l, &nocue_psu::PsuFamily::new(hid), &opts, Role::Meter, &mut devices, None),
        Kind::Scuf => {
            scuf = Arc::new(nocue_peripheral::ScufFamily::new(hid));
            discover(&l, scuf.as_ref(), &opts, Role::Meter, &mut devices, None);
            discover(&l, scuf.keys().as_ref(), &opts, Role::Keys, &mut devices, None);
            assert!(devices.iter().all(|d| matches!(d, Role::Meter(_))), "SCUF buttons without explicit consent");
            if let [Role::Meter(meter)] = devices.as_slice() {
                let options = meter.options();
                assert_eq!(options.len(), 1);
                assert_eq!(options[0].value, OptionValue::Choice("monitor".into()));
                if stage == Stage::Clean {
                    let read = l.call("SCUF battery", IO, |t| meter.read(t)).unwrap();
                    assert_eq!(read.len(), 2);
                    assert_eq!((read[0].value, read[1].value), (78.2, 1.0));
                }
            }
        }
        Kind::Lcd => {
            lcd = nocue_lcd::LcdFamily::new(hid);
            discover(&l, &lcd, &opts, Role::Screen, &mut devices, None);
            discover(&l, &lcd, &opts, Role::Lights, &mut devices, None);
            discover(&l, &lcd, &opts, Role::Meter, &mut devices, None);
        }
        Kind::Headset => {
            heads = nocue_headset::HeadsetFamily::new(hid);
            discover(&l, &heads.receivers(), &opts, Role::Meter, &mut devices, None);
            for role in &devices {
                role.use_device(&l, &mut Random(seed), false, &bus);
            }
            discover(&l, &heads, &opts, Role::Meter, &mut devices, None);
            discover(&l, &heads, &opts, Role::Lights, &mut devices, None);
            if let Some(report) = model.consumer_report() {
                discover(&l, &heads, &opts, Role::Keys, &mut devices, None);
                check_media(&l, &bus, &devices, report);
            }
        }
        Kind::Legacy => {
            legacy = nocue_legacy::LegacyFamily::new(hid);
            scan(&legacy);
            discover(&l, &legacy, &opts, Role::Meter, &mut devices, None);
            discover(&l, &legacy, &opts, Role::Keys, &mut devices, None);
        }
        Kind::Peripheral => {
            peripheral = nocue_peripheral::PeripheralFamily::new(hid);
            discover(&l, &peripheral, &opts, Role::Meter, &mut devices, None);
            if devices.iter().any(|r| r.device().identity().id.starts_with("receiver:")) {
                for role in &devices {
                    role.use_device(&l, &mut Random(seed), false, &bus);
                }
                discover(&l, &peripheral, &opts, Role::Meter, &mut devices, None);
            }
            discover(&l, &peripheral, &opts, Role::Lights, &mut devices, None);
            discover(&l, &peripheral, &opts, Role::Keys, &mut devices, None);
        }
        _ => {
            let family = manager.as_deref().unwrap();
            discover(&l, family, &opts, Role::Cooler, &mut devices, Some(family));
            if let Some(Role::Cooler(d)) = devices.first() {
                if stage == Stage::Clean && model.kind == Kind::Asetek {
                    check_asetek(&l, &**d);
                }
                let mut mask = match model.pid {
                    0x0c32 | 0x0c1c => 1,
                    0x0c3f => (1 << 2) | (1 << 4),
                    _ => 0,
                };
                for ch in d.channels().iter().filter(|ch| ch.kind == ChannelKind::Pump) {
                    let bit = if model.kind == Kind::Pro { ch.index - 1 } else { ch.index };
                    assert!(bit < 64);
                    mask |= 1u64 << bit;
                }
                bus.pumps.store(mask, Relaxed);
                if let Some(lights) = d.clone().lights() {
                    devices.push(Role::Lights(lights));
                }
            }
        }
    }
    if model.gated {
        assert!(devices.is_empty(), "unexpected open {model:?}");
    }
    if stage == Stage::Clean && !model.gated {
        assert!(!devices.is_empty(), "no clean open {model:?}");
        if model.receiver {
            assert!(devices.iter().any(|role| role.device().identity().id.starts_with("headset:")), "receiver missing child {model:?}");
        }
        if model.dongle() {
            assert!(devices.iter().any(|r| !r.device().identity().id.starts_with("receiver:")), "receiver missing peripheral {model:?}");
        }
        if matches!(model.pid, 0x2b2e | 0x1b41) || model.sabre_v2() || model.legacy_battery_report() {
            assert!(devices.iter().all(|r| matches!(r, Role::Meter(_))));
        }
        if model.dark_core_se() {
            assert!(matches!(devices.as_slice(), [Role::Meter(_), Role::Keys(_)]));
            assert_eq!(devices[0].device().identity(), devices[1].device().identity());
        }
    }
    if stage == Stage::Running {
        bus.enable();
    }
    if devices.is_empty() {
        return;
    }
    let start = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            let second = lane(1);
            let mut rng = Random(!seed);
            start.wait();
            for role in devices.iter().rev() {
                role.use_device(&second, &mut rng, true, &bus);
                if stage != Stage::Clean {
                    role.release(&second);
                }
            }
            if let Some(m) = manager.as_deref() {
                second.timed("concurrent hand back", OPEN, |t| m.hand_back(Which::Others, t));
            }
            if stage != Stage::Clean {
                for role in &devices {
                    second.timed("concurrent close", IO, |_| role.device().close());
                }
            }
        });
        start.wait();
        let mut rng = Random(seed);
        for role in &devices {
            role.use_device(&l, &mut rng, false, &bus);
        }
        if let Some(m) = manager.as_deref() {
            let id = &devices[0].device().identity().id;
            if stage == Stage::Payload {
                l.timed("distrust", IO, |_| m.distrust());
                let since = std::time::Instant::now();
                let listen = Which::Silent { patience: std::time::Duration::from_millis(2), since };
                l.timed("listen", IO, |t| m.hand_back(listen, t));
                l.timed("rescue unheard", OPEN, |t| m.hand_back(Which::Unheard { since }, t));
            }
            l.timed("concern", IO, |_| m.is_concerned());
            l.timed("hand back one", OPEN, |t| m.hand_back_one(id, t));
            l.timed("hand back all", OPEN, |t| m.hand_back(Which::All, t));
        }
        for role in devices.iter().rev() {
            role.release(&l);
        }
    });
    for role in devices.iter().rev() {
        l.timed("close", IO, |_| role.device().close());
    }
    if let Some(input) = &bus.media {
        assert_eq!(input.open_count(), 0, "media listener leaked an open handle");
        assert!(input.reports().is_empty());
    }
}
