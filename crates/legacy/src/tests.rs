// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{device::Fault, limit::Stop, option::OptionKind};
use nocue_fakes::{Fault as Damage, Firmware, Plug, World, info};
use std::{collections::HashSet, thread, time::Duration};

mod buttons;
mod monochrome;

fn padded(bytes: &[u8]) -> Vec<u8> {
    let mut data = vec![0; 65];
    data[1..1 + bytes.len()].copy_from_slice(bytes);
    data
}
fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(3))
}
fn model(pid: u16) -> Model {
    *MODELS.iter().chain(SETTINGS).find(|m| m.pid == pid).unwrap()
}

struct Sim {
    pid: u16,
    period: u8,
    iso: bool,
    active: bool,
    kept: usize,
    stop: Option<(u8, Stop)>,
    requested: bool,
}

impl Sim {
    fn new(pid: u16) -> Self {
        Self { pid, period: 1, iso: false, active: false, kept: 0, stop: None, requested: false }
    }
    fn info(&self) -> Vec<u8> {
        let mut data = padded(&[0xe, 1]);
        data[9..11].copy_from_slice(&[23, 1]);
        data[13..15].copy_from_slice(&[0x1c, 0x1b]);
        data[15..17].copy_from_slice(&self.pid.to_le_bytes());
        data[17] = self.period;
        data[21] = model(self.pid).class();
        data[24] = u8::from(self.iso);
        data
    }
}

impl Firmware for Sim {
    fn report(&mut self, bytes: &[u8], _now: Duration) -> Vec<Vec<u8>> {
        assert_eq!(bytes.len(), 65);
        assert_eq!(bytes[0], 0);
        let b = &bytes[1..];
        let m = model(self.pid);
        if let Some((cmd, stop)) = &self.stop
            && b[0] == *cmd
        {
            stop.request();
        }
        let used = match b {
            [0x0e, 1, ..] => {
                assert_eq!(bytes, padded(&[0xe, 1]));
                return vec![self.info()];
            }
            [7, 4, 1, ..] => {
                self.active = false;
                3
            }
            [7, 4, 2, ..] if matches!(self.pid, 0x1b3b | 0x0a34) => {
                self.active = true;
                3
            }
            [7, 5, 2, 0, mode, ..] => {
                assert_eq!(
                    *mode,
                    match m.class() {
                        0xc0 => 3,
                        0xc1 => 1,
                        0xc2 if self.pid == 0x1b3b => 4,
                        _ => panic!("wrong mode"),
                    }
                );
                self.active = true;
                5
            }
            [7, 0x22, 0x14, 0, ..] if self.active && m.class() == 0xc2 => {
                if self.pid == 0x1b3b {
                    49
                } else {
                    31
                }
            }
            [7, 0x25, 0, 0, ..] if self.active && self.pid == 0x1b3d => 13,
            [0x7f, 1..=4, count @ (24 | 36 | 48 | 60), 0, ..] if self.active && m.class() == 0xc0 => 4 + usize::from(*count),
            [7, 0x28, 1..=3, 3, 1 | 2, ..] if self.active && m.class() == 0xc0 => 5,
            [7, 0x27, 0, 0, 216, ..] if self.active && matches!(self.pid, 0x1b11 | 0x1b13 | 0x1b15 | 0x1b17) => 5,
            [7, 0x22, n @ 1..=5, 1, ..] if self.active && m.class() == 0xc1 => 4 + 4 * usize::from(*n),
            [7, 0x22, 6, 1, ..] if self.active && matches!(self.pid, 0x1b14 | 0x1b19 | 0x1b22) => 28,
            [7, 0x22, 15, 0, ..] if self.active && m.class() == 0xc1 => {
                for i in 0..15 {
                    assert_eq!(b[4 + i * 4], i as u8);
                }
                64
            }
            [7, 0x0a, 0, 0, rate @ (1 | 2 | 4 | 8), ..] if m.polling && !self.active => {
                assert_ne!(self.period, *rate);
                self.period = *rate;
                self.kept += 1;
                5
            }
            [7, 0x13, 0xd0..=0xd5, 0, 0, ..] if m.dpi.is_some() => {
                let (min, max) = m.dpi.unwrap();
                assert!((min..=max).contains(&u16::from_le_bytes([b[5], b[6]])));
                assert_eq!(&b[5..7], &b[7..9]);
                12
            }
            [7, 0x13, 2, 0, 1..=5, ..] | [7, 0x13, 4, 0, 0 | 1, ..] | [7, 0x13, 3, 0, 2..=6, ..] if m.dpi.is_some() => 5,
            [7, 0x13, 0x20, 0, 1..=4, ..] if self.pid == 0x1b34 => {
                self.kept += 1;
                5
            }
            [7, 0x30, 0, 0, 1 | 2, ..] if self.pid == 0x1b5a => {
                self.kept += 1;
                5
            }
            _ => panic!("Unexpected or prohibited NXP report {b:02x?}"),
        };
        assert!(b[used..].iter().all(|v| *v == 0));
        // An unwanted input report lets World also simulate disconnection during an unacknowledged write.
        vec![vec![0; 65]]
    }
    fn set_feature(&mut self, bytes: &[u8], _: Duration) -> DeviceResult<()> {
        assert_eq!(bytes, padded(&[0xe, 1]));
        self.requested = true;
        Ok(())
    }
    fn get_feature(&mut self, bytes: &mut [u8], _: Duration) -> DeviceResult<()> {
        assert!(std::mem::take(&mut self.requested));
        assert_eq!(bytes, &[0; 65]);
        bytes.copy_from_slice(&self.info());
        Ok(())
    }
}

fn descriptor(pid: u16) -> HidInfo {
    HidInfo { interface: Some(model(pid).interface()), usage_page: 0xffc2, ..info(pid, "mock", 65) }
}
fn setup(pid: u16) -> (LegacyFamily, Plug<Sim>) {
    let world = Arc::new(World::new());
    let plug = world.plug(descriptor(pid), Sim::new(pid));
    let mut family = LegacyFamily::new(world);
    family.simulate_blocked = true;
    (family, plug)
}
fn open(f: &LegacyFamily) -> Arc<dyn LightingDevice> {
    Family::<dyn LightingDevice>::open(f, "legacy:mock", &Options::new(), &limit()).unwrap().unwrap()
}
fn change(item: &DeviceOption) -> (OptionValue, OptionValue) {
    use OptionValue::*;
    match &item.kind {
        OptionKind::Number { min, max, .. } => (Number(if item.value == Number(*max) { *min } else { *max }), Number(min - 1)),
        OptionKind::Choice(choices) => {
            (choices.iter().map(|c| Choice(c.id.clone())).find(|v| v != &item.value).unwrap(), Choice("invalid".into()))
        }
        OptionKind::Color => (Color(Rgb::new(1, 2, 3)), Number(-1)),
        OptionKind::Text { max } => (Choice("a".repeat(*max)), Choice("\n".into())),
        OptionKind::Switch => (Switch(item.value != Switch(true)), Number(0)),
    }
}

#[test]
fn older_control_transfer_devices_and_unidentified_keyboards_never_receive_hid_probes() {
    let world = Arc::new(World::new());
    let family = LegacyFamily::new(world.clone());
    for pid in [0x0a60, 0x1b02, 0x1b04, 0x1b06, 0x1b07, 0x1b08, 0x1b09] {
        let control = world.plug(HidInfo { product_id: pid, path: format!("control-{pid}"), ..descriptor(0x1b11) }, Sim::new(pid));
        assert!(!Family::<dyn LightingDevice>::products(&family).contains(&pid));
        assert!(!Family::<dyn KeyDevice>::products(&family).contains(&pid));
        assert!(!Family::<dyn nocue_core::device::MeterDevice>::products(&family).contains(&pid));
        assert!(Family::<dyn LightingDevice>::find(&family).unwrap().is_empty());
        assert!(Family::<dyn KeyDevice>::find(&family).unwrap().is_empty());
        assert!(Family::<dyn nocue_core::device::MeterDevice>::find(&family).unwrap().is_empty());
        assert!(control.reports().is_empty());
    }
}

#[test]
fn only_known_lights_only_models_are_ever_offered() {
    let safe = [
        0x1b3b, 0xa34, 0x1b17, 0x1b37, 0x1b39, 0x1b3f, 0x1ba5, 0x1b36, 0x1b33, 0x1b13, 0x1b11, 0x1b82, 0x1b20, 0x1b44, 0x1bc6, 0x1b12,
        0x1b2f, 0x1b32, 0x1b3c, 0x1b15, 0x1b40, 0x1b3a, 0x1b14, 0x1b19, 0x1b22,
    ];
    let mut seen = HashSet::new();
    for m in MODELS {
        assert!(seen.insert(m.pid));
        let (mut f, plug) = setup(m.pid);
        f.simulate_blocked = false;
        let ready = safe.contains(&m.pid);
        assert_eq!(Family::<dyn LightingDevice>::find(&f).unwrap().len(), usize::from(ready));
        assert!(plug.reports().is_empty());
        assert_eq!(plug.open_count(), 0);
        assert_eq!(Family::<dyn LightingDevice>::open(&f, "legacy:mock", &Options::new(), &limit()).unwrap().is_some(), ready);
        assert_eq!(plug.reports().len(), usize::from(ready));
        assert_eq!(plug.open_count(), 0);
    }
}

#[test]
fn lighting_alone_leaves_dpi_buttons_and_sniper_with_the_mouse() {
    for pid in [0x1b12, 0x1b2f, 0x1b32, 0x1b3c] {
        let (mut family, plug) = setup(pid);
        family.simulate_blocked = false;
        assert!(Family::<dyn LightingDevice>::products(&family).contains(&pid));
        assert!(!Family::<dyn KeyDevice>::products(&family).contains(&pid));
        assert!(Family::<dyn KeyDevice>::find(&family).unwrap().is_empty());
        let wanted = Options::from([("stage".into(), OptionValue::Number(1)), ("snap".into(), OptionValue::Switch(true))]);
        let dev = Family::<dyn LightingDevice>::open(&family, "legacy:mock", &wanted, &limit()).unwrap().unwrap();
        assert_eq!(dev.options().iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["polling"]);
        let sabre = matches!(pid, 0x1b2f | 0x1b32);
        assert_eq!(dev.led_count(), if sabre { 4 } else { 15 });
        let frame = (0..dev.led_count() as u8).map(|n| Rgb::new(n + 1, 45, 67)).collect::<Vec<_>>();
        dev.show(&frame, &limit()).unwrap();
        dev.close();
        let mut colors = vec![7, 0x22, 15, 0];
        for slot in 0..15u8 {
            colors.push(slot);
            if !sabre {
                colors.extend([slot + 1, 45, 67]);
            } else if (1..=4).contains(&slot) {
                colors.extend([slot, 45, 67]);
            } else {
                colors.extend([0; 3]);
            }
        }
        assert_eq!(plug.reports(), [padded(&[0x0e, 1]), padded(&[7, 5, 2, 0, 1]), padded(&colors), padded(&[7, 4, 1])]);
    }
}

#[test]
fn early_mice_have_six_wire_addresses_and_never_take_dpi_control() {
    for pid in [0x1b14, 0x1b19, 0x1b22] {
        let (mut family, plug) = setup(pid);
        family.simulate_blocked = false;
        assert!(!Family::<dyn KeyDevice>::products(&family).contains(&pid));
        let dev = open(&family);
        let katar = pid == 0x1b22;
        assert_eq!(dev.led_count(), if katar { 1 } else { 4 });
        assert_eq!(dev.zones()[0].id, if katar { "logo" } else { "front" });
        let frame = (1..=dev.led_count()).map(|n| Rgb::new(n as u8, 25, 200)).collect::<Vec<_>>();
        dev.show(&frame, &limit()).unwrap();
        dev.release(&limit()).unwrap();
        let mut colors = vec![7, 0x22, 6, 1];
        for slot in 1..=6 {
            colors.push(slot);
            colors.extend(match (katar, slot) {
                (true, 1) => [1, 0, 0],
                (false, 1..=4) => [slot, 25, 200],
                _ => [0; 3],
            });
        }
        assert_eq!(plug.reports(), [padded(&[0xe, 1]), padded(&[7, 5, 2, 0, 1]), padded(&colors), padded(&[7, 4, 1])]);
    }
}

#[test]
fn red_rapidfire_uses_three_long_planes_with_unused_channels_dark() {
    let (family, plug) = setup(0x1b3a);
    let dev = open(&family);
    let mut frame = vec![Rgb::BLACK; dev.led_count()];
    frame[0] = Rgb::new(10, 20, 30); // brightness key, address 137
    dev.show(&frame, &limit()).unwrap();
    dev.close();
    let mut expected = vec![padded(&[0xe, 1]), padded(&[7, 5, 2, 0, 3])];
    for plane in 1..=3 {
        let mut last = padded(&[0x7f, 3, 48]);
        if plane == 1 {
            last[5 + 17] = 10;
        }
        expected.extend([
            padded(&[0x7f, 1, 60]),
            padded(&[0x7f, 2, 60]),
            last,
            padded(&[7, 0x28, plane, 3, if plane == 3 { 2 } else { 1 }]),
        ]);
    }
    expected.push(padded(&[7, 4, 1]));
    assert_eq!(plug.reports(), expected);
}

#[test]
fn early_red_strafe_is_packed_and_k63_has_no_keypad() {
    let (f, plug) = setup(0x1b15);
    let dev = open(&f);
    dev.show(&vec![Rgb::new(255, 200, 100); dev.led_count()], &limit()).unwrap();
    let mut expected = vec![padded(&[0x0e, 1]), padded(&[7, 5, 2, 0, 3])];
    for (n, count, off) in [(1, 60, 0usize), (2, 60, 48), (3, 60, 60), (4, 36, 36)] {
        let mut packet = padded(&[0x7f, n, count]);
        let end = 5 + usize::from(count);
        packet[end - off..end].fill(0x77);
        expected.push(packet);
    }
    expected.push(padded(&[7, 0x27, 0, 0, 216]));
    assert_eq!(plug.reports(), expected);
    let slots = Map::new(model(0x1b40), false).slots;
    assert!([20, 32, 44, 56, 68, 130, 142].iter().all(|key| slots.contains(key)));
    assert!([80, 92, 104, 116, 128, 140].iter().all(|key| !slots.contains(key)));
}

#[test]
fn k68_red_and_platinum_se_use_only_ordinary_key_lighting() {
    for pid in [0x1b3f, 0x1ba5, 0x1b82] {
        let (mut family, plug) = setup(pid);
        family.simulate_blocked = false;
        let dev = open(&family);
        let options = dev.options();
        let expected: &[&str] = match pid {
            0x1b3f => &["polling", "brightness", "mono"],
            0x1ba5 => &["brightness", "mono"],
            _ => &[],
        };
        assert_eq!(options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), expected);
        assert_eq!(dev.zones().len(), 1);
        let mut frame = vec![Rgb::BLACK; dev.led_count()];
        let slots = Map::new(model(pid), false).slots;
        frame[slots.iter().position(|v| *v == 0).unwrap()] = Rgb::new(10, 20, 30);
        dev.show(&frame, &limit()).unwrap();
        dev.release(&limit()).unwrap();
        let mut expected = vec![padded(&[0x0e, 1]), padded(&[7, 5, 2, 0, 3])];
        for plane in 1..=3 {
            let level = if pid == 0x1b82 || plane == 1 { plane * 10 } else { 0 };
            expected.extend([
                padded(&[0x7f, 1, 60, 0, level]),
                padded(&[0x7f, 2, 60, 0]),
                padded(&[0x7f, 3, 24, 0]),
                padded(&[7, 0x28, plane, 3, if plane == 3 { 2 } else { 1 }]),
            ]);
        }
        expected.push(padded(&[7, 4, 1]));
        assert_eq!(plug.reports(), expected);
    }
}

#[test]
fn full_table_lifecycle_and_every_setting() {
    for &m in MODELS {
        let (f, plug) = setup(m.pid);
        let found = Family::<dyn LightingDevice>::find(&f).unwrap();
        assert_eq!(found.len(), 1);
        assert!(plug.reports().is_empty());
        let dev = open(&f);
        assert_eq!(dev.identity().id, found[0].id);
        assert_eq!(dev.identity().firmware.as_deref(), Some("1.23"));
        assert_eq!(
            dev.kind(),
            Some(match m.class() {
                0xc0 => DeviceKind::Keyboard,
                0xc1 => DeviceKind::Mouse,
                _ => DeviceKind::Accessory,
            })
        );
        assert!(!dev.identity().is_tested);
        assert!(Family::<dyn LightingDevice>::open(&f, "legacy:mock", &Options::new(), &limit()).is_err());
        assert_eq!(plug.open_count(), 1);
        let mut count = 0;
        for zone in dev.zones() {
            assert_eq!(zone.offset, count);
            assert_ne!(zone.count, 0);
            assert_eq!(zone.places.len(), if zone.shape == nocue_core::device::LedShape::Field { zone.count } else { 0 });
            count += zone.count;
        }
        assert_eq!(dev.led_count(), count);
        assert!(dev.max_fps() > 0);
        assert!(dev.show(&[], &limit()).is_err());
        assert!(dev.set_option("unknown", &OptionValue::Switch(true), &limit()).is_err());
        assert_eq!(plug.reports(), [padded(&[0xe, 1])]);
        let frame = vec![Rgb::new(11, 22, 33); count];
        dev.show(&frame, &limit()).unwrap();
        let mut kept = 0;
        for item in dev.options() {
            // Changing the USB interval hands the lights back. Start a fresh frame before testing live changes.
            if !lock(&plug.firmware).active {
                dev.show(&frame, &limit()).unwrap();
            }
            let (good, bad) = change(&item);
            let before = plug.reports().len();
            assert_eq!(dev.set_option(&item.id, &bad, &limit()).unwrap_err().fault, Fault::NotAllowed);
            assert_eq!(plug.reports().len(), before);
            dev.set_option(&item.id, &good, &limit()).unwrap();
            kept += usize::from(item.is_kept);
            let written = plug.reports().len();
            assert!(written > before);
            dev.set_option(&item.id, &good, &limit()).unwrap();
            assert_eq!(plug.reports().len(), written);
            assert!(dev.options().iter().any(|o| o.id == item.id && o.value == good));
        }
        assert_eq!(lock(&plug.firmware).kept, kept);
        dev.show(&frame, &limit()).unwrap();
        dev.release(&limit()).unwrap();
        dev.release(&limit()).unwrap();
        assert_eq!(plug.reports().last(), Some(&padded(&[7, 4, 1])));
        assert!(!lock(&plug.firmware).active);
        dev.close();
        assert_eq!(plug.open_count(), 0);
        assert!(dev.show(&frame, &limit()).unwrap_err().is_lost());
        assert!(dev.release(&limit()).unwrap_err().is_lost());
        let dev = open(&f);
        plug.unplug();
        assert!(dev.show(&frame, &limit()).unwrap_err().is_lost());
        assert!(Family::<dyn LightingDevice>::find(&f).unwrap().is_empty());
        dev.close();
        assert_eq!(plug.open_count(), 0);
    }
}

#[test]
fn identification_is_strict_and_a_failed_probe_is_silent_after_the_query() {
    for damage in [
        Damage::Short(24),
        Damage::Silent,
        Damage::Late(Duration::from_secs(1)),
        Damage::Unplug,
        Damage::Wrong { at: 0, byte: 1 },
        Damage::Wrong { at: 2, byte: 2 },
        Damage::Wrong { at: 13, byte: 1 },
        Damage::Wrong { at: 15, byte: 4 },
        Damage::Wrong { at: 21, byte: 0xc1 },
        Damage::Wrong { at: 24, byte: 255 },
    ] {
        let (f, plug) = setup(0x1b33);
        plug.fault(damage);
        assert!(Family::<dyn LightingDevice>::open(&f, "legacy:mock", &Options::new(), &limit()).is_err());
        assert_eq!(plug.open_count(), 0);
        assert_eq!(plug.reports(), [padded(&[0xe, 1])]);
    }
    let (f, plug) = setup(0x1b33);
    plug.fault(Damage::Double);
    let dev = open(&f);
    lock(&plug.firmware).period = 4;
    dev.set_option("polling", &OptionValue::Choice("250".into()), &limit()).unwrap();
    assert_eq!(lock(&plug.firmware).kept, 0);
    lock(&plug.firmware).period = 7;
    assert!(dev.set_option("polling", &OptionValue::Choice("500".into()), &limit()).is_err());
    dev.close();
    let reopened = open(&f);
    assert!(reopened.options().is_empty());
    assert_eq!(lock(&plug.firmware).kept, 0);
}

#[test]
fn descriptor_and_feature_fallback() {
    for input_len in [0, 65] {
        let w = Arc::new(World::new());
        let desc = HidInfo { input_len, feature_len: 65, ..descriptor(0x1b3b) };
        let plug = w.plug(desc, Sim::new(0x1b3b));
        if input_len == 65 {
            plug.fault(Damage::Silent);
        }
        let f = LegacyFamily::new(w);
        assert_eq!(open(&f).led_count(), 15);
        assert_eq!(plug.open_count(), 0);
        assert!(!lock(&plug.firmware).requested);
    }
    let w = Arc::new(World::new());
    let f = LegacyFamily::new(w.clone());
    for d in [HidInfo { usage_page: 1, ..descriptor(0x1b33) }, HidInfo { interface: Some(0), ..descriptor(0x1b33) }] {
        w.plug(d, Sim::new(0x1b33));
    }
    assert!(Family::<dyn LightingDevice>::find(&f).unwrap().is_empty());
    let plug = w.plug(HidInfo { output_len: 64, ..descriptor(0x1b33) }, Sim::new(0x1b33));
    assert!(Family::<dyn LightingDevice>::open(&f, "legacy:mock", &Options::new(), &limit()).is_err());
    assert!(plug.reports().is_empty());
}

#[test]
fn mat_stand_and_three_zone_packets() {
    for (pid, slots) in [
        (0x1b3b, vec![14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0]),
        (0xa34, vec![0, 1, 2, 3, 8, 4, 5, 6, 7]),
        (0x1b3d, vec![0, 1, 2]),
    ] {
        let (f, plug) = setup(pid);
        let dev = open(&f);
        let frame: Vec<_> = (0..slots.len() as u8).map(|i| Rgb::new(i, 50 + i, 100 + i)).collect();
        dev.show(&frame, &limit()).unwrap();
        dev.close();
        let mut expected = vec![padded(&[0xe, 1])];
        match pid {
            0x1b3b => expected.extend([padded(&[7, 4, 2]), padded(&[7, 5, 2, 0, 4])]),
            0xa34 => expected.push(padded(&[7, 4, 2])),
            _ => expected.push(padded(&[7, 5, 2, 0, 3])),
        }
        let mut data = if pid == 0x1b3d { vec![7, 0x25, 0, 0] } else { vec![7, 0x22, 0x14, 0] };
        for i in slots {
            data.extend([i, 50 + i, 100 + i]);
        }
        expected.extend([padded(&data), padded(&[7, 4, 1])]);
        assert_eq!(plug.reports(), expected);
    }
}

#[test]
fn keyboard_addresses_planes_lengths_and_nibbles() {
    for &m in MODELS {
        for iso in [true, false] {
            let map = Map::new(m, iso);
            let slots: HashSet<_> = map.slots.iter().copied().collect();
            assert_eq!(slots.len(), map.slots.len(), "{}", m.name);
            if m.class() == 0xc0 && m.pid != 0x1b3d {
                assert_eq!(slots.contains(&16), iso);
                assert_eq!(slots.contains(&114), iso);
                assert_eq!(slots.contains(&102), !iso);
            }
        }
    }
    for (pid, planes, size) in [(0x1b36, 1, 48), (0x1b40, 1, 48), (0x1b33, 3, 24), (0x1b2d, 3, 48)] {
        let (f, plug) = setup(pid);
        let dev = open(&f);
        let slots = Map::new(model(pid), false).slots;
        let mut frame = vec![Rgb::BLACK; dev.led_count()];
        for (i, slot) in slots.iter().enumerate() {
            if matches!(slot, 0 | 60 | 120 | 162) {
                frame[i] = Rgb::new(1, 2, 3);
            }
        }
        dev.show(&frame, &limit()).unwrap();
        let reports = plug.reports();
        assert_eq!(reports.len(), 2 + 4 * planes);
        assert_eq!(reports[1], padded(&[7, 5, 2, 0, 3]));
        for i in 0..planes {
            let level = i as u8 + 1;
            for j in 0..3 {
                let mut packet = padded(&[0x7f, j + 1, if j == 2 { size } else { 60 }, 0, level]);
                if pid == 0x1b2d && j == 2 {
                    packet[47] = level;
                }
                assert_eq!(reports[2 + 4 * i + usize::from(j)], packet);
            }
            assert_eq!(reports[5 + i * 4], padded(&[7, 0x28, level, 3, if i + 1 == planes && pid != 0x1b40 { 2 } else { 1 }]));
        }
    }
    let (f, plug) = setup(0x1b13);
    let dev = open(&f);
    let mut pixels = vec![Rgb::WHITE; dev.led_count()];
    let slots = Map::new(model(0x1b13), false).slots;
    pixels[slots.iter().position(|v| *v == 0).unwrap()] = Rgb::new(0, 64, 255);
    pixels[slots.iter().position(|v| *v == 1).unwrap()] = Rgb::new(32, 224, 128);
    dev.show(&pixels, &limit()).unwrap();
    let mut expected = vec![padded(&[0xe, 1]), padded(&[7, 5, 2, 0, 3])];
    for n in 1..=4 {
        let mut packet = padded(&[0x7f, n, if n == 4 { 36 } else { 60 }]);
        match n {
            1 => packet[5] = 0x67,
            2 => packet[17] = 5,
            3 => packet[29] = 0x30,
            _ => {}
        }
        expected.push(packet);
    }
    expected.push(padded(&[7, 0x27, 0, 0, 216]));
    assert_eq!(plug.reports(), expected);
}

#[test]
fn a_saved_button_response_can_be_reset_after_reconnect_even_without_readback() {
    use OptionValue::*;
    for (pid, id, saved, usual, command) in [
        (0x1b5a, "optimize", Switch(true), Switch(false), [7, 0x30, 0, 0, 1]),
        (0x1b34, "response", Choice("1".into()), Choice("2".into()), [7, 0x13, 0x20, 0, 2]),
    ] {
        for options in [Options::from([(id.into(), saved.clone())]), Options::new()] {
            let (f, plug) = setup(pid);
            let dev = Family::<dyn LightingDevice>::open(&f, "legacy:mock", &options, &limit()).unwrap().unwrap();
            let option = dev.options().into_iter().find(|o| o.id == id).unwrap();
            assert_eq!(&option.value, options.get(id).unwrap_or(&usual));
            assert_eq!(option.usual, usual);
            assert_eq!(lock(&plug.firmware).kept, 0);
            plug.clear();
            dev.set_option(id, &usual, &limit()).unwrap();
            dev.set_option(id, &usual, &limit()).unwrap();
            assert_eq!(plug.reports(), [padded(&command)]);
        }
    }
}

#[test]
fn mouse_commands_and_only_passing_settings_restore() {
    use OptionValue::*;
    let (f, plug) = setup(0x1b5a);
    let options = Options::from([
        ("dpi2".into(), Number(0x1234)),
        ("color2".into(), Color(Rgb::new(11, 22, 33))),
        ("stage".into(), Number(3)),
        ("snap".into(), Switch(true)),
        ("dpi1".into(), Number(-1)),
        ("polling".into(), Choice("125".into())),
        ("optimize".into(), Switch(true)),
    ]);
    let dev = Family::<dyn LightingDevice>::open(&f, "legacy:mock", &options, &limit()).unwrap().unwrap();
    assert_eq!(
        plug.reports(),
        [
            padded(&[0xe, 1]),
            padded(&[7, 0x13, 0xd2, 0, 0, 0x34, 0x12, 0x34, 0x12, 11, 22, 33]),
            padded(&[7, 0x13, 2, 0, 3]),
            padded(&[7, 0x13, 4, 0, 1]),
        ]
    );
    assert_eq!(lock(&plug.firmware).kept, 0);
    plug.clear();
    dev.show(&[Rgb::new(1, 2, 3), Rgb::new(4, 5, 6), Rgb::new(7, 8, 9)], &limit()).unwrap();
    assert_eq!(plug.reports().last(), Some(&padded(&[7, 0x22, 3, 1, 2, 1, 2, 3, 3, 4, 5, 6, 4, 7, 8, 9])));
    dev.release(&limit()).unwrap();
    plug.clear();
    dev.set_option("polling", &Choice("125".into()), &limit()).unwrap();
    dev.set_option("optimize", &Switch(true), &limit()).unwrap();
    assert_eq!(plug.reports(), [padded(&[0xe, 1]), padded(&[7, 0x0a, 0, 0, 8]), padded(&[7, 0x30, 0, 0, 2])]);
    assert_eq!(lock(&plug.firmware).kept, 2);
    let (f, plug) = setup(0x1b34);
    let dev = open(&f);
    dev.set_option("lift", &Number(6), &limit()).unwrap();
    dev.set_option("dpi0", &Number(800), &limit()).unwrap();
    dev.set_option("response", &Choice("4".into()), &limit()).unwrap();
    assert_eq!(
        plug.reports(),
        [padded(&[0xe, 1]), padded(&[7, 0x13, 3, 0, 6]), padded(&[7, 0x13, 0xd0, 0, 0, 32, 3, 32, 3]), padded(&[7, 0x13, 0x20, 0, 4])]
    );
}

#[test]
fn disconnect_at_each_packet_including_open_and_handback() {
    for m in MODELS {
        let pid = m.pid;
        let count = match m.format {
            Format::Mat => 5,
            Format::Unlit => unreachable!(),
            Format::Stand | Format::ThreeZones | Format::Mouse(_) => 4,
            Format::Limited(_) => 8,
            Format::Red(model::Layout::Lux | model::Layout::K63) => 7,
            Format::Full(_) | Format::Red(_) => 15,
        };
        for n in 0..count {
            let (f, plug) = setup(pid);
            for _ in 0..n {
                plug.fault(Damage::Pass);
            }
            plug.fault(Damage::Unplug);
            let result = Family::<dyn LightingDevice>::open(&f, "legacy:mock", &Options::new(), &limit()).and_then(|d| {
                let d = d.unwrap();
                d.show(&vec![Rgb::WHITE; d.led_count()], &limit())?;
                d.release(&limit())
            });
            assert!(result.unwrap_err().is_lost());
            assert_eq!(plug.reports().len(), n + 1);
            assert!(Family::<dyn LightingDevice>::find(&f).unwrap().is_empty());
            assert_eq!(plug.open_count(), 0);
        }
    }
}

#[test]
fn stop_during_setup_or_frame_and_retry() {
    for (pid, when) in [(0x1b3b, 7), (0x1b33, 0x7f)] {
        let (f, plug) = setup(pid);
        let dev = open(&f);
        let stop = Stop::new();
        let stopped = Limit::new(Duration::from_secs(1), &stop);
        lock(&plug.firmware).stop = Some((when, stop));
        let frame = vec![Rgb::WHITE; dev.led_count()];
        assert_eq!(dev.show(&frame, &stopped).unwrap_err().fault, Fault::Stopped);
        assert_eq!(plug.reports().last(), Some(&padded(&[7, 4, 1])));
        assert!(!lock(&plug.firmware).active);
        let sent = plug.reports().len();
        assert_eq!(dev.show(&frame, &Limit::time_only(Duration::ZERO)).unwrap_err().fault, Fault::Timeout);
        assert_eq!(plug.reports().len(), sent);
        dev.show(&frame, &limit()).unwrap();
        drop(dev);
        assert_eq!(plug.reports().last(), Some(&padded(&[7, 4, 1])));
        assert_eq!(plug.open_count(), 0);
    }
}

#[test]
fn concurrent_frames_never_mix() {
    let (f, plug) = setup(0x1b33);
    let dev = open(&f);
    thread::scope(|scope| {
        for value in [24, 123] {
            let dev = dev.clone();
            scope.spawn(move || dev.show(&vec![Rgb::new(value, value, value); dev.led_count()], &limit()).unwrap());
        }
    });
    dev.release(&limit()).unwrap();
    let packets = plug.reports();
    assert_eq!(packets.len(), 27);
    let a = packets[2][5];
    let b = packets[14][5];
    assert!(matches!((a, b), (24, 123) | (123, 24)));
    for (n, q) in packets[2..26].iter().enumerate() {
        if n % 4 == 3 {
            assert_eq!(q[2], 0x28);
        } else {
            assert_eq!(q[2], (n % 4 + 1) as u8);
            let value = if n < 12 { a } else { b };
            assert!(q[5..].iter().all(|v| *v == 0 || *v == value));
        }
    }
}

#[test]
fn cold_mk2_and_shared_product_numbers() {
    let (f, plug) = setup(0x1b49);
    plug.fault(Damage::Silent);
    let dev = open(&f);
    assert_eq!(plug.reports(), [padded(&[0xe, 1]), padded(&[0xe, 1])]);
    dev.close();
    plug.clear();
    plug.fault(Damage::Wrong { at: 15, byte: 0 });
    assert!(Family::<dyn LightingDevice>::open(&f, "legacy:mock", &Options::new(), &limit()).is_err());
    assert_eq!(plug.reports(), [padded(&[0xe, 1])]);
    let world = Arc::new(World::new());
    let family = LegacyFamily::new(world.clone());
    let other = world.plug(HidInfo { usage_page: 0xff42, ..descriptor(0x1bc6) }, Sim::new(0x1bc6));
    assert!(Family::<dyn LightingDevice>::find(&family).unwrap().is_empty());
    world.plug(descriptor(0x1bc6), Sim::new(0x1bc6));
    let dev = open(&family);
    dev.show(&vec![Rgb::BLACK; dev.led_count()], &limit()).unwrap();
    assert!(other.reports().is_empty());
}
