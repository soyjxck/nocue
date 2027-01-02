// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::key::{KeyChange, KeyEvent, Press};
use std::{collections::BTreeSet, time::Instant};

mod settings;

const MK2: &[u16] = &[0x1b49, 0x1b55, 0x1b6b, 0x1b48];
const OPTIONAL: &[u16] = &[0x1b17, 0x1b39, 0x1b36, 0x1b33, 0x1b13, 0x1b11, 0x1b20];
const CONTROLS: &[u16] = &[
    0x1b3d, 0x1b4f, 0x1b38, 0x1b49, 0x1b55, 0x1b6b, 0x1b2d, 0x1b48, 0x1b34, 0x1b74, 0x1b75, 0x1b5d, 0x1b2e, 0x1b5a, 0x1b5c, 0x1b1e, 0x1b3e,
    0x1b8b,
];

struct Buttons;
impl Firmware for Buttons {
    fn report(&mut self, _: &[u8], _: Duration) -> Vec<Vec<u8>> {
        panic!("Write on the button collection")
    }
}

// Firmware handles every button until 07 04 02. Only 07 04 01 gives them back.
struct Board {
    sim: Sim,
    own: bool,
    assignments: BTreeMap<u8, u8>,
    stage: u8,
    stop: Option<(usize, Stop)>,
    count: usize,
}
impl Board {
    fn new(pid: u16) -> Self {
        Self { sim: Sim::new(pid), own: true, assignments: BTreeMap::new(), stage: 2, stop: None, count: 0 }
    }
}
impl Firmware for Board {
    fn report(&mut self, bytes: &[u8], now: Duration) -> Vec<Vec<u8>> {
        self.count += 1;
        if let Some((n, stop)) = &self.stop
            && *n == self.count
        {
            stop.request();
        }
        let b = &bytes[1..];
        let keyboard = model(self.sim.pid).class() == 0xc0;
        let used = match b {
            [0x0e, 1, ..] if OPTIONAL.contains(&self.sim.pid) => {
                let mut answer = self.sim.info();
                answer[9] = 0x30;
                return vec![answer];
            }
            [7, 4, 2, ..] => {
                assert!(self.own);
                self.own = false;
                3
            }
            [7, 4, 1, ..] => {
                self.own = true;
                self.assignments.clear();
                self.stage = 2;
                return self.sim.report(bytes, now);
            }
            [7, 0x40, n @ 1..=30, 0, ..] if !self.own => {
                let end = 4 + 2 * usize::from(*n);
                for pair in b[4..end].as_chunks::<2>().0 {
                    assert!(matches!(pair[1], 0xc0 | 0x40 | 0xc1));
                    if !keyboard && pair[0] <= 3 {
                        assert_eq!(pair[1], 0xc0);
                    }
                    if keyboard
                        && !matches!(pair[0],70|71|96..=101|120..=125|130..=131)
                        && !(self.sim.pid == 0x1b11 && matches!(pair[0], 126..=129 | 132..=143))
                    {
                        assert_eq!(pair[1], 0xc0);
                    }
                    self.assignments.insert(pair[0], pair[1]);
                }
                end
            }
            [7, 0x48, 0 | 0xa0..=0xaf, ..] if keyboard && !self.own => 3,
            [7, 0x13, 2, 0, n @ 0..=5, ..] if !keyboard && !self.own => {
                self.stage = *n;
                5
            }
            [7, 5, ..] => {
                assert!(!self.own && !self.assignments.is_empty() || self.own && OPTIONAL.contains(&self.sim.pid));
                return self.sim.report(bytes, now);
            }
            _ => return self.sim.report(bytes, now),
        };
        assert_eq!(bytes, padded(&b[..used]));
        vec![vec![0; 65]]
    }
}

fn input(pid: u16) -> HidInfo {
    let len = if model(pid).class() == 0xc0 { 21 } else { 10 };
    HidInfo {
        path: "buttons".into(),
        interface: Some(0),
        usage_page: 0xff00 | u16::from(model(pid).class()),
        usage: 2,
        input_len: len,
        output_len: 0,
        ..descriptor(pid)
    }
}
struct Rig {
    family: LegacyFamily,
    device: Plug<Board>,
    buttons: Plug<Buttons>,
}
impl Rig {
    fn new(pid: u16) -> Self {
        let world = Arc::new(World::new());
        let device = world.plug(descriptor(pid), Board::new(pid));
        let buttons = world.plug(input(pid), Buttons);
        Self { family: LegacyFamily::new(world), device, buttons }
    }
    fn keys(&self) -> Arc<dyn KeyDevice> {
        Family::<dyn KeyDevice>::open(&self.family, "legacy:mock", &Options::new(), &limit()).unwrap().unwrap()
    }
    fn light(&self) -> Arc<dyn LightingDevice> {
        open(&self.family)
    }
    fn own(&self) -> bool {
        let board = lock(&self.device.firmware);
        board.own && board.assignments.is_empty() && !board.sim.active
    }
    fn press(&self, bits: &[usize]) {
        let mut report = vec![0; self.buttons.info().input_len];
        report[0] = 3;
        for &i in bits {
            report[1 + i / 8] |= 1 << (i % 8);
        }
        self.buttons.inject(report);
    }
}
fn soon(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_millis(950);
    while !ready() {
        assert!(Instant::now() < end, "Button action did not arrive");
        thread::sleep(Duration::from_millis(3));
    }
}
fn paint(dev: &dyn LightingDevice) {
    dev.show(&vec![Rgb::WHITE; dev.led_count()], &limit()).unwrap();
}
fn val(dev: &dyn LightingDevice, id: &str) -> OptionValue {
    dev.options().into_iter().find(|o| o.id == id).unwrap().value
}
fn listen(keys: &dyn KeyDevice) {
    assert_eq!(keys.next_key(&Limit::time_only(Duration::from_millis(95))).unwrap(), None);
}
fn event(keys: &dyn KeyDevice, id: &str, change: KeyChange) {
    let key = keys.keys().iter().position(|k| k.id == id).unwrap();
    assert_eq!(keys.next_key(&limit()).unwrap(), Some(KeyEvent { key, change }));
}

#[test]
fn products_and_discovery_require_the_right_companion() {
    let family = LegacyFamily::new(Arc::new(World::new()));
    let lights = Family::<dyn LightingDevice>::products(&family);
    let buttons = Family::<dyn KeyDevice>::products(&family);
    assert_eq!(
        buttons.iter().copied().collect::<BTreeSet<_>>(),
        CONTROLS.iter().chain(OPTIONAL).chain(&[0x1b4b, 0x1b51]).copied().collect()
    );
    assert_eq!(lights.len(), CONTROLS.len() + 25);
    for m in MODELS {
        let rig = Rig::new(m.pid);
        assert_eq!(Family::<dyn LightingDevice>::find(&rig.family).unwrap().len(), usize::from(lights.contains(&m.pid)));
        assert_eq!(Family::<dyn KeyDevice>::find(&rig.family).unwrap().len(), usize::from(buttons.contains(&m.pid)));
        assert!(rig.device.reports().is_empty() && rig.buttons.reports().is_empty());
        assert_eq!(rig.device.open_count() + rig.buttons.open_count(), 0);
    }
    let pid = 0x1b2d;
    for variant in 0..10 {
        let world = Arc::new(World::new());
        let device = world.plug(descriptor(pid), Board::new(pid));
        let mut second = input(pid);
        match variant {
            0 => second.usage_page = 1,
            1 => second.serial = None,
            2 => second.serial = Some("different".into()),
            3 => second.input_len = 20,
            4 => second.interface = Some(1),
            7 => second.usage = 3,
            8 => second.usage_page = 0xffc1,
            9 => second.usage_page = 0xffc2,
            5 => {
                world.plug(HidInfo { path: "ambiguous".into(), ..input(pid) }, Buttons);
            }
            _ => {
                world.plug(HidInfo { path: "duplicate".into(), ..descriptor(pid) }, Board::new(pid));
            }
        }
        let companion = world.plug(second, Buttons);
        let family = LegacyFamily::new(world);
        assert!(Family::<dyn KeyDevice>::find(&family).unwrap().is_empty());
        assert!(Family::<dyn LightingDevice>::find(&family).unwrap().is_empty());
        assert_eq!(device.open_count() + companion.open_count(), 0);
    }
}

#[test]
fn windows_button_collections_are_distinct_from_the_vendor_status_collection() {
    for &pid in CONTROLS.iter().chain(OPTIONAL).chain(&[0x1b4b, 0x1b51]) {
        let world = Arc::new(World::new());
        let main = HidInfo { feature_len: 65, usage: 4, ..descriptor(pid) };
        world.plug(main, Board::new(pid));
        let status = HidInfo { path: "status".into(), usage_page: 0xffc2, usage: 3, input_len: 64, ..input(pid) };
        let status = world.plug(status, Buttons);
        let keys = HidInfo { input_len: 64, ..input(pid) };
        world.plug(keys.clone(), Buttons);
        let family = LegacyFamily::new(world.clone());
        let found = family.scan(true).unwrap();
        assert_eq!(found.len(), 1, "{pid:04x}");
        assert_eq!(found[0].input.as_ref(), Some(&keys));
        if !model(pid).dark_core() {
            assert_eq!(family.scan(false).unwrap().len(), 1);
            let keys = Family::<dyn KeyDevice>::open(&family, "legacy:mock", &Options::new(), &limit()).unwrap().unwrap();
            assert!(!keys.keys().is_empty());
            assert_eq!(status.open_count(), 0);
            keys.close();
        }
        world.plug(HidInfo { path: "duplicate".into(), ..keys }, Buttons);
        assert!(family.scan(true).unwrap().is_empty());
    }
}

struct BusyInput {
    world: Arc<World>,
    busy: AtomicBool,
}

impl HidSystem for BusyInput {
    fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
        self.world.enumerate(vendor)
    }
    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn nocue_core::hid::HidConnection>> {
        if info.interface == Some(0) && self.busy.load(Ordering::Acquire) {
            return Err(DeviceError::not_allowed("The button collection is busy."));
        }
        self.world.open(info)
    }
}

#[test]
fn optional_buttons_can_join_a_running_lighting_job_after_arrival_or_an_open_error() {
    for &pid in OPTIONAL {
        let world = Arc::new(World::new());
        let device = world.plug(descriptor(pid), Board::new(pid));
        let busy = Arc::new(BusyInput { world: world.clone(), busy: AtomicBool::new(true) });
        let family = LegacyFamily::new(busy.clone());
        let buttons = (pid != 0x1b13).then(|| world.plug(input(pid), Buttons));
        let lights = open(&family);
        paint(&*lights);
        assert!(!lights.options().iter().any(|o| o.id == "lock.alt_tab"));
        let buttons = buttons.unwrap_or_else(|| world.plug(input(pid), Buttons));
        let saved = Options::from([("lock.alt_tab".into(), OptionValue::Switch(true))]);
        let open_keys = || Family::<dyn KeyDevice>::open(&family, "legacy:mock", &saved, &limit());
        assert_eq!(open_keys().err().unwrap().fault, Fault::NotAllowed);
        assert!(lock(&device.firmware).own);
        busy.busy.store(false, Ordering::Release);
        let keys = open_keys().unwrap().unwrap();
        assert!(!keys.keys().is_empty());
        assert_eq!((device.open_count(), buttons.open_count()), (1, 1));
        assert_eq!(val(&*lights, "lock.alt_tab"), OptionValue::Switch(true));
        paint(&*lights);
        assert!(lock(&device.firmware).own);
        keys.take_keys(&BTreeSet::from(["lock".into()]), &limit()).unwrap();
        listen(&*keys);
        let mut press = vec![0; buttons.info().input_len];
        press[0] = 3;
        press[13] = 1;
        buttons.inject(press);
        event(&*keys, "lock", KeyChange::Down);
        keys.close();
        paint(&*lights);
        assert!(lock(&device.firmware).own);
    }
}

#[test]
fn unnumbered_first_generation_input_never_becomes_a_key_job() {
    for &pid in OPTIONAL {
        let rig = Rig::new(pid);
        rig.device.fault(Damage::Wrong { at: 9, byte: 0x15 });
        let lights = rig.light();
        assert!(Family::<dyn KeyDevice>::open(&rig.family, "legacy:mock", &Options::new(), &limit()).unwrap().is_none());
        assert_eq!(rig.buttons.open_count(), 0);
        assert!(!lights.options().iter().any(|o| o.id == "lock"));
        paint(&*lights);
        assert!(lock(&rig.device.firmware).own);
        assert!(!rig.device.reports().iter().any(|p| p[1..4] == [7, 4, 2]));
    }
}

#[test]
fn optional_keyboard_maps_keep_the_lighting_only_path_and_their_actual_extra_keys() {
    for &pid in OPTIONAL {
        for iso in [false, true] {
            let rig = Rig::new(pid);
            lock(&rig.device.firmware).sim.iso = iso;
            let lights = rig.light();
            paint(&*lights);
            assert!(!rig.device.reports().iter().any(|p| p[1..4] == [7, 4, 2]));
            let keys = Family::<dyn KeyDevice>::open(&rig.family, "legacy:mock", &Options::new(), &limit()).unwrap();
            if pid == 0x1b33 && iso {
                assert!(keys.is_none());
                assert!(!lights.options().iter().any(|o| o.id == "lock"));
                continue;
            }
            let keys = keys.unwrap();
            let (count, extra, id, bit) = match pid {
                0x1b17 | 0x1b39 => (92, 5, "volume.up", 130),
                0x1b36 | 0x1b33 => (113, 9, "mute", 97),
                0x1b13 => (112, 9, "next", 101),
                0x1b11 => (135, 31, "g18", 143),
                0x1b20 => (105, 2, "brightness", 71),
                _ => unreachable!(),
            };
            assert_eq!(keys.keys().len(), extra);
            assert!(keys.keys().iter().all(|k| k.is_dial || k.place.is_some()));
            assert!(keys.take_keys(&BTreeSet::from(["a".into()]), &limit()).is_err());
            keys.take_keys(&BTreeSet::from([id.into()]), &limit()).unwrap();
            listen(&*keys);
            paint(&*lights);
            let table = lock(&rig.device.firmware).assignments.clone();
            assert_eq!(table.len(), count + usize::from(iso), "{pid:x}");
            assert_eq!(table.contains_key(&49), iso);
            assert_eq!(table.contains_key(&80), !iso);
            assert_eq!(table.contains_key(&81), iso);
            assert_eq!(table.contains_key(&146), matches!(pid, 0x1b17 | 0x1b39));
            assert_eq!(table.contains_key(&102), !matches!(pid, 0x1b17 | 0x1b39));
            assert!(table.iter().all(|(&address, &mode)| mode != 0x40 || address == bit));
            if pid != 0x1b20 {
                assert_eq!(table[&bit], 0x40);
            }
            rig.press(&[1, 4, 32, usize::from(bit)]);
            rig.press(&[]);
            event(&*keys, id, KeyChange::Down);
            event(&*keys, id, KeyChange::Up);
            keys.take_keys(&BTreeSet::new(), &limit()).unwrap();
            assert!(rig.own());
            paint(&*lights);
            assert!(lock(&rig.device.firmware).own);
            lights.set_option("lock", &OptionValue::Switch(true), &limit()).unwrap();
            assert!(rig.device.reports().contains(&padded(&[7, 0x48, 0xa1])));
            rig.press(&[96]);
            rig.press(&[]);
            soon(|| lock(&rig.device.firmware).own);
            lights.close();
            assert!(rig.own());
        }
    }
}

#[test]
fn lux_brightness_and_conversion_never_need_a_keyboard_takeover() {
    let rig = Rig::new(0x1b36);
    let lights = rig.light();
    let keys = rig.keys();
    assert_eq!(lights.options().iter().filter(|o| o.id == "brightness").count(), 1);
    lights.set_option("brightness", &OptionValue::Number(50), &limit()).unwrap();
    assert_eq!(rig.device.reports(), [padded(&[0xe, 1])]);
    lights.show(&vec![Rgb::new(0, 192, 32); lights.led_count()], &limit()).unwrap();
    assert_eq!(rig.device.reports()[2][5], 0);
    lights.set_option("mono", &OptionValue::Choice("max".into()), &limit()).unwrap();
    assert_eq!(rig.device.reports()[6][5], 96);
    assert!(lock(&rig.device.firmware).own);
    assert!(rig.buttons.reports().is_empty());
    lights.release(&limit()).unwrap();
    assert!(rig.own());
    keys.close();
}

#[test]
fn k95_has_eighteen_g_keys_and_four_mode_keys_without_exposing_typing() {
    let rig = Rig::new(0x1b11);
    let keys = rig.keys();
    let mut pairs = vec![(132, "mr".to_owned()), (133, "m1".to_owned()), (134, "m2".to_owned()), (135, "m3".to_owned())];
    pairs.extend((120..=129).chain(136..=143).enumerate().map(|(i, bit)| (bit, format!("g{}", i + 1))));
    let taken = pairs.iter().map(|(_, id)| id.clone()).collect();
    keys.take_keys(&taken, &limit()).unwrap();
    listen(&*keys);
    for (bit, id) in pairs {
        assert_eq!(lock(&rig.device.firmware).assignments[&bit], 0x40);
        rig.press(&[0, 4, 55, usize::from(bit)]);
        rig.press(&[]);
        event(&*keys, &id, KeyChange::Down);
        event(&*keys, &id, KeyChange::Up);
    }
    rig.press(&[130, 131]);
    rig.press(&[]);
    listen(&*keys);
    keys.close();
    assert!(rig.own());
}

#[test]
fn saved_lock_does_not_take_the_keyboard_but_shortcut_choices_survive() {
    for pid in [0x1b49, 0x1b2d, 0x1b38, 0x1b33] {
        let rig = Rig::new(pid);
        let saved = Options::from([("lock".into(), OptionValue::Switch(true)), ("lock.alt_tab".into(), OptionValue::Switch(true))]);
        let lights = Family::<dyn LightingDevice>::open(&rig.family, "legacy:mock", &saved, &limit()).unwrap().unwrap();
        paint(&*lights);
        assert!(!lights.options().iter().any(|o| o.id == "lock"));
        assert_eq!(val(&*lights, "lock.alt_tab"), OptionValue::Switch(true));
        assert!(!rig.device.reports().iter().any(|p| p[1..3] == [7, 0x48] && p[3] & 1 != 0));
        assert_eq!(lock(&rig.device.firmware).own, OPTIONAL.contains(&pid));
    }
}

#[test]
fn shortcut_flags_apply_only_with_windows_lock_and_return_to_lights_alone() {
    for pid in [0x1b3d, 0x1b17, 0x1b11, 0x1b33, 0x1b49] {
        let rig = Rig::new(pid);
        let lights = rig.light();
        paint(&*lights);
        let before = rig.device.reports().len();
        for id in ["lock.alt_tab", "lock.alt_f4", "lock.shift_tab"] {
            lights.set_option(id, &OptionValue::Switch(true), &limit()).unwrap();
        }
        assert_eq!(rig.device.reports().len(), before);
        lights.set_option("lock", &OptionValue::Switch(true), &limit()).unwrap();
        assert!(rig.device.reports().contains(&padded(&[7, 0x48, 0xaf])));
        for (id, mask) in [("lock.alt_f4", 0xab), ("lock.shift_tab", 0xa3), ("lock.alt_tab", 0xa1)] {
            lights.set_option(id, &OptionValue::Switch(false), &limit()).unwrap();
            assert!(rig.device.reports().contains(&padded(&[7, 0x48, mask])));
        }
        lights.set_option("lock", &OptionValue::Switch(false), &limit()).unwrap();
        assert_eq!(lock(&rig.device.firmware).own, OPTIONAL.contains(&pid));
        lights.close();
        assert!(rig.own());
    }
}

#[test]
fn each_model_shares_one_pair_of_handles_and_restores_every_button() {
    for &pid in CONTROLS {
        let rig = Rig::new(pid);
        let keys = rig.keys();
        let lights = rig.light();
        assert_eq!(keys.identity().id, lights.identity().id);
        assert!(keys.options().is_empty());
        assert!(!keys.keys().is_empty());
        assert_eq!(rig.device.open_count(), 1);
        assert_eq!(rig.buttons.open_count(), 1);
        assert_eq!(rig.device.reports(), [padded(&[0xe, 1])]);
        assert!(Family::<dyn KeyDevice>::open(&rig.family, "legacy:mock", &Options::new(), &limit()).is_err());
        assert_eq!(keys.take_keys(&BTreeSet::from(["left".into()]), &limit()).unwrap_err().fault, Fault::NotAllowed);
        assert_eq!(keys.needs_hands(), matches!(pid, 0x1b1e | 0x1b3e | 0x1b8b));
        if keys.needs_hands() {
            paint(&*lights);
            assert!(rig.own());
            assert_eq!(rig.device.reports().len(), 1);
            listen(&*keys);
        }
        paint(&*lights);
        assert!(!rig.own());
        let assignments = lock(&rig.device.firmware).assignments.clone();
        let n = match pid {
            0x1b3d | 0x1b2d => 120,
            0x1b38 => 112,
            0x1b4f => 113,
            _ if MK2.contains(&pid) => 114,
            0x1b34 | 0x1b75 => 6,
            0x1b74 | 0x1b5d => 7,
            0x1b2e | 0x1b5a => 8,
            0x1b5c => 10,
            _ => 17,
        };
        assert_eq!(assignments.len(), n, "{pid:x}");
        for (address, mode) in assignments {
            let expected = match (pid, address) {
                (0x1b1e | 0x1b3e | 0x1b8b, 9..=20) | (0x1b2e | 0x1b5a | 0x1b5c, 8) => 0x40,
                (_, 71) if !MK2.contains(&pid) => 0xc1,
                _ => 0xc0,
            };
            assert_eq!(mode, expected);
        }
        for item in lights.options() {
            let (good, bad) = change(&item);
            assert_eq!(lights.set_option(&item.id, &bad, &limit()).unwrap_err().fault, Fault::NotAllowed);
            lights.set_option(&item.id, &good, &limit()).unwrap();
            assert_eq!(val(&*lights, &item.id), good);
            paint(&*lights);
        }
        keys.close();
        assert!(rig.own());
        assert!(keys.next_key(&limit()).unwrap_err().is_lost());
        paint(&*lights);
        assert_eq!(rig.own(), keys.needs_hands());
        lights.close();
        assert!(rig.own());
        assert_eq!(rig.device.open_count() + rig.buttons.open_count(), 0);
        let lights = rig.light();
        let keys = rig.keys();
        if keys.needs_hands() {
            listen(&*keys);
        }
        paint(&*lights);
        drop(lights);
        assert!(rig.own());
        drop(keys);
        assert_eq!(rig.device.open_count() + rig.buttons.open_count(), 0);
    }
}

#[test]
fn scimitar_clicks_all_twelve_usual_keys_and_times_out_without_frames() {
    let rig = Rig::new(0x1b8b);
    let lights = rig.light();
    let keys = rig.keys();
    paint(&*lights);
    assert!(rig.own());
    listen(&*keys);
    paint(&*lights);
    let usages = [0x1e, 0x1f, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2d, 0x2e];
    for (i, usage) in usages.iter().enumerate() {
        let id = format!("side{}", i + 1);
        assert_eq!(keys.keys().iter().find(|k| k.id == id).unwrap().usual, Some(Press::Key(*usage)));
        rig.press(&[i + 8]);
        rig.press(&[i + 8]);
        rig.press(&[]);
        event(&*keys, &id, KeyChange::Clicked);
    }
    rig.press(&[5, 6]);
    soon(|| val(&*lights, "stage") == OptionValue::Number(3) && val(&*lights, "profile") == OptionValue::Number(2));
    listen(&*keys);
    assert!(!rig.own());
    thread::sleep(Duration::from_millis(1950));
    soon(|| rig.own());
    paint(&*lights);
    assert!(rig.own());
    rig.press(&[8]); // A stale event from hardware mode cannot reach a later session.
    listen(&*keys);
    paint(&*lights);
    listen(&*keys);
    keys.take_keys(&BTreeSet::new(), &limit()).unwrap();
    assert!(rig.own());
}

#[test]
fn the_driver_handles_dpi_and_sniper_even_when_no_app_is_listening() {
    for &pid in &[0x1b34, 0x1b74, 0x1b75, 0x1b5d, 0x1b2e, 0x1b5a, 0x1b5c] {
        let rig = Rig::new(pid);
        let settings = Options::from([
            ("stage".into(), OptionValue::Number(2)),
            ("dpi2".into(), OptionValue::Number(2310)),
            ("polling".into(), OptionValue::Choice("125".into())),
        ]);
        let dev = Family::<dyn LightingDevice>::open(&rig.family, "legacy:mock", &settings, &limit()).unwrap().unwrap();
        assert_eq!(rig.device.reports().len(), 1);
        paint(&*dev);
        assert!(rig.device.reports().iter().any(|b| b[1..10] == [7, 0x13, 0xd2, 0, 0, 6, 9, 6, 9]));
        assert_eq!(lock(&rig.device.firmware).sim.kept, 0);
        rig.press(&[5]);
        rig.press(&[5]);
        rig.press(&[]);
        soon(|| val(&*dev, "stage") == OptionValue::Number(3));
        if matches!(pid, 0x1b2e | 0x1b5a | 0x1b5c) {
            rig.press(&[7]);
            soon(|| lock(&rig.device.firmware).stage == 0);
            rig.press(&[6, 7]);
            soon(|| val(&*dev, "stage") == OptionValue::Number(2));
            assert_eq!(lock(&rig.device.firmware).stage, 0);
            dev.set_option("stage", &OptionValue::Number(1), &limit()).unwrap();
            assert_eq!(lock(&rig.device.firmware).stage, 0);
            rig.press(&[]);
            soon(|| lock(&rig.device.firmware).stage == 1);
            rig.press(&[7]);
            soon(|| lock(&rig.device.firmware).stage == 0);
        }
        if matches!(pid, 0x1b5d | 0x1b5c) {
            rig.press(&[24]);
            soon(|| val(&*dev, "profile") == OptionValue::Number(2));
            if pid == 0x1b5c {
                rig.press(&[25]);
                soon(|| val(&*dev, "profile") == OptionValue::Number(1));
                rig.press(&[]);
                rig.press(&[25]);
                soon(|| val(&*dev, "profile") == OptionValue::Number(3));
            }
        }
        dev.release(&limit()).unwrap();
        assert!(rig.own());
        assert_eq!(lock(&rig.device.firmware).stage, 2);
    }
}

#[test]
fn brightness_lock_and_profile_are_local_and_typing_is_never_reported() {
    for (pid, step) in [(0x1b3d, 20), (0x1b4f, 33), (0x1b38, 33), (0x1b2d, 20)].into_iter().chain(MK2.iter().map(|&pid| (pid, 33))) {
        let rig = Rig::new(pid);
        let light = rig.light();
        let keys = rig.keys();
        let profiles = pid == 0x1b2d || MK2.contains(&pid);
        let brightness = if profiles { "brightness1" } else { "brightness" };
        assert!(keys.keys().iter().all(|key| key.usual.is_none()));
        assert!(keys.take_keys(&BTreeSet::from(["a".into()]), &limit()).is_err());
        paint(&*light);
        rig.press(&[4, 7, 32, 71, 96]);
        rig.press(&[5, 31, 71, 96]);
        rig.press(&[]);
        soon(|| rig.device.reports().contains(&padded(&[7, 0x48, 0xa1])));
        assert!(!light.options().iter().any(|o| o.id == "lock"));
        assert_eq!(val(&*light, brightness), OptionValue::Number(0));
        assert!(rig.device.reports().contains(&padded(&[7, 0x48, 0xa1])));
        rig.press(&[71]);
        rig.press(&[]);
        soon(|| val(&*light, brightness) == OptionValue::Number(step));
        if profiles {
            rig.press(&[70]);
            rig.press(&[]);
            soon(|| val(&*light, "profile") == OptionValue::Number(2));
        }
        rig.press(&[97, 98, 99, 100, 101, 130]);
        rig.press(&[]);
        listen(&*keys);
        let mut take = BTreeSet::from(["volume.up".into()]);
        if matches!(pid, 0x1b2d | 0x1b3d) {
            take.insert("g1".into());
        }
        keys.take_keys(&take, &limit()).unwrap();
        listen(&*keys);
        assert_eq!(lock(&rig.device.firmware).assignments[&130], 0x40);
        rig.press(&[4, 130]);
        rig.press(&[]);
        if pid == 0x1b38 || profiles {
            event(&*keys, "volume.up", KeyChange::Clicked);
        } else {
            event(&*keys, "volume.up", KeyChange::Down);
            event(&*keys, "volume.up", KeyChange::Up);
        }
        if take.contains("g1") {
            rig.press(&[120]);
            rig.press(&[]);
            event(&*keys, "g1", KeyChange::Down);
            event(&*keys, "g1", KeyChange::Up);
        }
        keys.take_keys(&BTreeSet::new(), &limit()).unwrap();
        assert!(rig.own());
    }
}

#[test]
fn assignment_expires_with_no_new_key_call_even_if_frames_continue() {
    let rig = Rig::new(0x1b2e);
    let keys = rig.keys();
    let lights = rig.light();
    let job = BTreeSet::from(["dpi.up".into()]);
    keys.take_keys(&job, &limit()).unwrap();
    listen(&*keys);
    paint(&*lights);
    assert_eq!(lock(&rig.device.firmware).assignments[&6], 0x40);
    rig.press(&[5]);
    rig.press(&[]);
    event(&*keys, "dpi.up", KeyChange::Down);
    event(&*keys, "dpi.up", KeyChange::Up);
    assert_eq!(val(&*lights, "stage"), OptionValue::Number(2));
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(2150) {
        paint(&*lights);
        thread::sleep(Duration::from_millis(40));
    }
    paint(&*lights);
    assert!(rig.device.reports().contains(&padded(&[7, 4, 1])));
    assert_eq!(lock(&rig.device.firmware).assignments[&6], 0xc0);
    rig.press(&[5]);
    soon(|| val(&*lights, "stage") == OptionValue::Number(3));
    rig.press(&[]);
    listen(&*keys);
    assert_eq!(lock(&rig.device.firmware).assignments[&6], 0x40);
    rig.press(&[5]);
    event(&*keys, "dpi.up", KeyChange::Down);
    lights.release(&limit()).unwrap();
    assert!(rig.own());
    event(&*keys, "dpi.up", KeyChange::Up);
}

#[test]
fn failed_listener_returns_the_keys_and_requires_a_new_connection() {
    for unplug in [false, true] {
        let rig = Rig::new(0x1b2e);
        let light = rig.light();
        let keys = rig.keys();
        paint(&*light);
        rig.press(&[7]);
        soon(|| lock(&rig.device.firmware).stage == 0);
        if unplug {
            rig.buttons.unplug();
        } else {
            rig.buttons.inject(vec![3, 0]);
        }
        soon(|| rig.own());
        assert!(keys.next_key(&limit()).unwrap_err().is_lost());
        assert!(light.show(&vec![Rgb::WHITE; light.led_count()], &limit()).unwrap_err().is_lost());
        soon(|| rig.buttons.open_count() + rig.device.open_count() == 0);
    }
}

#[test]
fn stop_at_each_step_of_takeover_always_returns_the_keys() {
    for pid in [0x1b2d, 0x1b2e, 0x1b8b] {
        let rig = Rig::new(pid);
        let light = rig.light();
        let keys = rig.keys();
        if keys.needs_hands() {
            listen(&*keys);
        }
        paint(&*light);
        let count = rig.device.reports().len() - 1;
        light.release(&limit()).unwrap();
        for i in 1..=count {
            if keys.needs_hands() {
                listen(&*keys);
            }
            let stop = Stop::new();
            let mut firmware = lock(&rig.device.firmware);
            firmware.stop = Some((firmware.count + i, stop.clone()));
            drop(firmware);
            assert_eq!(
                light.show(&vec![Rgb::WHITE; light.led_count()], &Limit::new(Duration::from_secs(2), &stop)).unwrap_err().fault,
                Fault::Stopped
            );
            assert!(rig.own());
            assert_eq!(rig.device.reports().last(), Some(&padded(&[7, 4, 1])));
        }
    }
}

#[test]
fn unplug_at_every_control_report_and_reopen_in_hardware_mode() {
    for &pid in CONTROLS {
        let rig = Rig::new(pid);
        let light = rig.light();
        let keys = rig.keys();
        if keys.needs_hands() {
            listen(&*keys);
        }
        paint(&*light);
        light.release(&limit()).unwrap();
        for n in 0..rig.device.reports().len() {
            let run = Rig::new(pid);
            for _ in 0..n {
                run.device.fault(Damage::Pass);
            }
            run.device.fault(Damage::Unplug);
            let result = Family::<dyn LightingDevice>::open(&run.family, "legacy:mock", &Options::new(), &limit()).and_then(|d| {
                let light = d.unwrap();
                let keys = run.keys();
                if keys.needs_hands() {
                    listen(&*keys);
                }
                light.show(&vec![Rgb::WHITE; light.led_count()], &limit())?;
                light.release(&limit())
            });
            assert!(result.unwrap_err().is_lost());
            assert_eq!(run.device.open_count() + run.buttons.open_count(), 0);
            let fresh = Rig::new(pid);
            let _new = fresh.light();
            assert!(fresh.own());
        }
    }
}

#[test]
fn the_app_gets_one_release_for_each_delivered_press_on_disconnect() {
    let rig = Rig::new(0x1b2d);
    let keys = rig.keys();
    keys.take_keys(&BTreeSet::from(["g1".into(), "g2".into(), "g3".into()]), &limit()).unwrap();
    listen(&*keys);
    rig.press(&[120, 121, 122]);
    event(&*keys, "g1", KeyChange::Down);
    event(&*keys, "g2", KeyChange::Down);
    rig.buttons.unplug();
    soon(|| rig.own());
    event(&*keys, "g1", KeyChange::Up);
    event(&*keys, "g2", KeyChange::Up);
    assert!(keys.next_key(&limit()).unwrap_err().is_lost());
}

#[test]
fn a_short_key_poll_cannot_leave_an_incomplete_assignment() {
    let rig = Rig::new(0x1b8b);
    let lights = rig.light();
    let keys = rig.keys();
    keys.take_keys(&BTreeSet::from(["side1".into()]), &limit()).unwrap();
    assert_eq!(keys.next_key(&Limit::time_only(Duration::from_millis(5))).unwrap(), None);
    assert!(rig.own());
    paint(&*lights);
    assert!(rig.own());
    listen(&*keys);
    paint(&*lights);
    rig.press(&[8]);
    rig.press(&[]);
    event(&*keys, "side1", KeyChange::Down);
    event(&*keys, "side1", KeyChange::Up);
}

#[test]
fn only_verified_layouts_have_assignments() {
    for pid in [0x1b3d, 0x1b38, 0x1b4f, 0x1b2d].into_iter().chain(MK2.iter().copied()) {
        let rig = Rig::new(pid);
        lock(&rig.device.firmware).sim.iso = true;
        if matches!(pid, 0x1b3d | 0x1b38) {
            let err = Family::<dyn LightingDevice>::open(&rig.family, "legacy:mock", &Options::new(), &limit()).err().unwrap();
            assert_eq!(err.fault, Fault::BadReply);
            assert!(rig.own());
            assert_eq!(rig.device.reports(), [padded(&[0xe, 1])]);
            assert_eq!(rig.device.open_count() + rig.buttons.open_count(), 0);
        } else {
            let lights = rig.light();
            paint(&*lights);
            let board = lock(&rig.device.firmware);
            assert_eq!(board.assignments[&49], 0xc0);
            assert_eq!(board.assignments[&81], 0xc0);
            assert!(!board.assignments.contains_key(&80));
        }
    }
}

#[test]
fn mk2_keeps_the_profile_button_and_omits_platinum_macro_keys() {
    for &pid in MK2 {
        let rig = Rig::new(pid);
        let keys = rig.keys();
        let light = rig.light();
        paint(&*light);
        assert!(Map::new(model(pid), false).slots.ends_with(&[47, 59]));
        assert!(keys.keys().iter().any(|key| key.id == "profile" && key.place.is_some()));
        let assignments = lock(&rig.device.firmware).assignments.clone();
        for bit in [70, 71, 96] {
            assert_eq!(assignments[&bit], 0xc0);
        }
        assert!(assignments.range(120..=125).next().is_none());
        for profile in [2, 3, 1] {
            rig.press(&[70]);
            rig.press(&[70]);
            rig.press(&[]);
            soon(|| val(&*light, "profile") == OptionValue::Number(profile));
        }
    }
}

#[test]
fn unsupported_keyboard_maps_do_not_take_control() {
    for layout in 2..=4 {
        for pid in [0x1b4f, 0x1b2d].into_iter().chain(MK2.iter().copied()) {
            let rig = Rig::new(pid);
            rig.device.fault(Damage::Wrong { at: 24, byte: layout });
            let err = Family::<dyn LightingDevice>::open(&rig.family, "legacy:mock", &Options::new(), &limit()).err().unwrap();
            assert_eq!(err.fault, Fault::BadReply);
            assert!(rig.own());
            assert_eq!(rig.device.reports(), [padded(&[0xe, 1])]);
        }
    }
}

#[test]
fn simultaneous_jobs_and_frames_still_handle_a_press_and_release() {
    let rig = Rig::new(0x1b5a);
    let family = rig.family.clone();
    let open_lights = thread::spawn(move || open(&family));
    let keys = rig.keys();
    let lights = open_lights.join().unwrap();
    assert_eq!(rig.device.open_count(), 1);
    assert_eq!(rig.buttons.open_count(), 1);
    paint(&*lights);
    let device = lights.clone();
    let frames = thread::spawn(move || {
        for _ in 0..100 {
            paint(&*device);
        }
    });
    rig.press(&[7]);
    soon(|| lock(&rig.device.firmware).stage == 0);
    rig.press(&[]);
    soon(|| lock(&rig.device.firmware).stage == 2);
    frames.join().unwrap();
    keys.close();
    assert!(rig.own());
}
