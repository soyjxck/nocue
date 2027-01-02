// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{device::MeterDevice, option::OptionValue::*};

const WIRED: u16 = 0x1b4b;
const RADIO: u16 = 0x1b51;

struct DarkCore {
    board: Board,
    request: Option<u8>,
    linked: bool,
    wrong_pid: bool,
    queries: Vec<u8>,
}

impl Firmware for DarkCore {
    fn report(&mut self, packet: &[u8], now: Duration) -> Vec<Vec<u8>> {
        assert!(self.request.is_none());
        assert!(self.linked || packet == padded(&[7, 4, 1]));
        match &packet[1..] {
            [7, 4, 1 | 2, ..] => {}
            [7, 0x40, 9, 0, ..] => assert!(!self.board.own),
            [7, 0x13, 0xd0..=0xd3, 0, 0, ..] | [7, 0x13, 2, 0, 0..=3, ..] | [7, 0x13, 3, 0, 3..=4, ..] | [7, 0x13, 4, 0, 0..=1, ..] => {
                assert!(!self.board.own);
            }
            [7, 0x0a, ..] => assert!(self.board.own && self.board.sim.pid == WIRED),
            _ => panic!("No presets, lighting, pairing, stored settings or interrupt queries"),
        }
        self.board.report(packet, now)
    }
    fn set_feature(&mut self, bytes: &[u8], _: Duration) -> DeviceResult<()> {
        assert!(matches!(bytes, [0, 0x0e, 1 | 0x50 | 0x51, ..]));
        assert_eq!(bytes, padded(&[0xe, bytes[2]]));
        assert!(self.request.replace(bytes[2]).is_none());
        self.queries.push(bytes[2]);
        Ok(())
    }
    fn get_feature(&mut self, bytes: &mut [u8], _: Duration) -> DeviceResult<()> {
        assert_eq!(bytes, &[0; 65]);
        let cmd = self.request.take().unwrap();
        bytes[1..3].copy_from_slice(&[0x0e, cmd]);
        match cmd {
            1 => {
                bytes.copy_from_slice(&self.board.sim.info());
                if self.wrong_pid {
                    bytes[15] ^= 1;
                }
            }
            0x50 => {
                assert!(self.linked);
                bytes[5..7].copy_from_slice(&[3, 2]);
            }
            0x51 => {
                assert_eq!(self.board.sim.pid, RADIO);
                bytes[5] = if self.linked { 2 } else { 0 };
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

struct Mouse {
    family: LegacyFamily,
    device: Plug<DarkCore>,
    input: Plug<Buttons>,
    id: String,
}

impl Mouse {
    fn new(pid: u16) -> Self {
        let world = Arc::new(World::new());
        let info = HidInfo { feature_len: 65, ..descriptor(pid) };
        let device = world.plug(info, DarkCore { board: Board::new(pid), request: None, linked: true, wrong_pid: false, queries: vec![] });
        let input = world.plug(input(pid), Buttons);
        let family = LegacyFamily::new(world);
        let id = format!("dark-core-se:{pid:04X}:mock");
        assert!(Family::<dyn LightingDevice>::find(&family).unwrap().is_empty());
        assert!(!Family::<dyn LightingDevice>::products(&family).contains(&pid));
        assert!(Family::<dyn LightingDevice>::open(&family, &id, &Options::new(), &limit()).unwrap().is_none());
        assert_eq!(Family::<dyn MeterDevice>::find(&family).unwrap()[0].id, id);
        assert_eq!(Family::<dyn KeyDevice>::find(&family).unwrap()[0].id, id);
        assert!(lock(&device.firmware).queries.is_empty());
        Self { family, device, input, id }
    }
    fn meter(&self, options: &Options) -> Arc<dyn MeterDevice> {
        Family::<dyn MeterDevice>::open(&self.family, &self.id, options, &limit()).unwrap().unwrap()
    }
    fn keys(&self) -> Arc<dyn KeyDevice> {
        Family::<dyn KeyDevice>::open(&self.family, &self.id, &Options::new(), &limit()).unwrap().unwrap()
    }
    fn report(&self, id: u8, buttons: u8, profile: bool) {
        let mut packet = vec![0; self.input.info().input_len];
        packet[0] = id;
        packet[1] = buttons;
        packet[4] = u8::from(profile);
        packet[5] = 0x30; // movement must not hide a release
        self.input.inject(packet);
    }
    fn stage(&self) -> u8 {
        lock(&self.device.firmware).board.stage
    }
    fn own(&self) -> bool {
        lock(&self.device.firmware).board.own
    }
}

#[test]
fn se_button_recovery_keeps_the_battery_port_and_requires_a_verified_mouse() {
    for present in [false, true] {
        let world = Arc::new(World::new());
        let device = world.plug(
            HidInfo { feature_len: 65, ..descriptor(WIRED) },
            DarkCore { board: Board::new(WIRED), request: None, linked: true, wrong_pid: false, queries: vec![] },
        );
        let busy = Arc::new(BusyInput { world: world.clone(), busy: AtomicBool::new(true) });
        let family = LegacyFamily::new(busy.clone());
        let buttons = present.then(|| world.plug(input(WIRED), Buttons));
        let id = format!("dark-core-se:{WIRED:04X}:mock");
        let saved = Options::from([("software".into(), Switch(true))]);
        let meter = Family::<dyn MeterDevice>::open(&family, &id, &saved, &limit()).unwrap().unwrap();
        assert_eq!(meter.read(&limit()).unwrap()[0].value, 75.);
        assert!(meter.options().is_empty());
        assert!(device.reports().is_empty());
        let buttons = buttons.unwrap_or_else(|| world.plug(input(WIRED), Buttons));
        let open_keys = || Family::<dyn KeyDevice>::open(&family, &id, &saved, &limit());
        busy.busy.store(false, Ordering::Release);
        lock(&device.firmware).wrong_pid = true;
        assert_eq!(open_keys().err().unwrap().fault, Fault::BadReply);
        assert!(device.reports().is_empty());
        lock(&device.firmware).wrong_pid = false;
        let keys = open_keys().unwrap().unwrap();
        assert!(!keys.keys().is_empty());
        assert_eq!((device.open_count(), buttons.open_count()), (1, 1));
        assert!(device.reports().is_empty());
        meter.read(&limit()).unwrap();
        assert!(!lock(&device.firmware).board.own);
        meter.close();
        keys.close();
        assert!(lock(&device.firmware).board.own);
    }
}

#[test]
fn se_jobs_share_one_port_and_software_dpi_is_opt_in() {
    for pid in [WIRED, RADIO] {
        let rig = Mouse::new(pid);
        let meter = rig.meter(&Options::from([("polling".into(), Choice("125".into())), ("dpi2".into(), Number(2345))]));
        let keys = rig.keys();
        assert_eq!(keys.identity(), meter.identity());
        assert_eq!(rig.device.open_count(), 1);
        assert_eq!(rig.input.open_count(), 1);
        assert_eq!(lock(&rig.device.firmware).queries, [1]);
        assert_eq!(
            keys.keys().iter().map(|k| k.id.as_str()).collect::<Vec<_>>(),
            ["back", "forward", "dpi.up", "dpi.down", "sniper", "profile"]
        );
        assert!(keys.take_keys(&BTreeSet::from(["left".into()]), &limit()).is_err());
        assert_eq!(meter.read(&limit()).unwrap().iter().find(|r| r.id == "battery").unwrap().value, 75.0);
        assert!(meter.set_option("sleep", &Choice("1".into()), &limit()).is_err());
        assert!(meter.set_option("lift", &Number(2), &limit()).is_err());
        assert!(meter.set_option("dpi0", &Number(16001), &limit()).is_err());
        meter.set_option("dpi0", &Number(100), &limit()).unwrap();
        meter.set_option("dpi3", &Number(16000), &limit()).unwrap();
        assert!(rig.device.reports().is_empty());
        meter.set_option("software", &Switch(true), &limit()).unwrap();
        let reports = rig.device.reports();
        assert_eq!(reports[0], padded(&[7, 4, 2]));
        assert_eq!(reports[1], padded(&[7, 0x40, 9, 0, 1, 0xc0, 2, 0xc0, 3, 0xc0, 4, 0xc0, 5, 0xc0, 6, 0xc0, 7, 0xc0, 8, 0x40, 25, 0xc0]));
        assert_eq!(reports[2], padded(&[7, 0x13, 0xd0, 0, 0, 100, 0, 100, 0, 255, 255, 0]));
        assert_eq!(reports[4], padded(&[7, 0x13, 0xd2, 0, 0, 0x29, 9, 0x29, 9, 0, 255, 0]));
        assert_eq!(reports[6], padded(&[7, 0x13, 2, 0, 2]));
        assert_eq!(reports[7], padded(&[7, 0x13, 4, 0, 0]));
        assert_eq!(reports[8], padded(&[7, 0x13, 3, 0, 3]));
        rig.report(3, 0x20, false);
        rig.report(3, 0, false);
        soon(|| rig.stage() == 3);
        rig.report(3, 0x80, false);
        soon(|| rig.stage() == 0);
        rig.report(4, 0, false);
        rig.report(3, 0x80, true);
        let value = |id: &str| meter.options().into_iter().find(|o| o.id == id).unwrap().value;
        soon(|| value("profile") == Number(2));
        assert_eq!(rig.stage(), 0);
        meter.set_option("stage2", &Number(2), &limit()).unwrap();
        assert_eq!(rig.stage(), 0);
        rig.report(3, 0, false);
        soon(|| rig.stage() == 2);
        rig.report(3, 0x40, false);
        rig.report(3, 0, false);
        soon(|| rig.stage() == 1);
        assert_eq!(value("stage"), Number(3));
        assert_eq!(value("stage2"), Number(1));
        meter.set_option("software", &Switch(false), &limit()).unwrap();
        assert!(rig.own());
        assert_eq!(meter.set_option("polling", &Choice("125".into()), &limit()).is_ok(), pid == WIRED);
        assert_eq!(lock(&rig.device.firmware).board.sim.kept, usize::from(pid == WIRED));
        keys.close();
        meter.close();
        assert_eq!(rig.device.open_count() + rig.input.open_count(), 0);
    }
}

#[test]
fn radio_loss_returns_control_and_releases_a_remapped_key() {
    let rig = Mouse::new(RADIO);
    let keys = rig.keys();
    let meter = rig.meter(&Options::new());
    lock(&rig.device.firmware).linked = false;
    assert_eq!(meter.read(&limit()).unwrap().len(), 1);
    assert!(meter.set_option("software", &Switch(true), &limit()).is_err());
    assert!(rig.device.reports().is_empty());
    lock(&rig.device.firmware).linked = true;
    keys.take_keys(&BTreeSet::from(["back".into()]), &limit()).unwrap();
    assert!(keys.next_key(&Limit::time_only(Duration::from_millis(200))).unwrap().is_none());
    assert_eq!(lock(&rig.device.firmware).board.assignments[&4], 0x40);
    rig.report(3, 8, false);
    event(&*keys, "back", KeyChange::Down);
    lock(&rig.device.firmware).linked = false;
    rig.report(4, 0, false);
    soon(|| rig.own());
    event(&*keys, "back", KeyChange::Up);
    assert!(keys.next_key(&limit()).unwrap_err().is_lost());
    assert_eq!(rig.device.reports().last(), Some(&padded(&[7, 4, 1])));
}

#[test]
fn offline_meter_releases_held_keys_before_reactivation_and_never_replays_a_stale_press() {
    let rig = Mouse::new(RADIO);
    let meter = rig.meter(&Options::new());
    let keys = rig.keys();
    keys.take_keys(&BTreeSet::from(["forward".into()]), &limit()).unwrap();
    assert!(keys.next_key(&Limit::time_only(Duration::from_millis(250))).unwrap().is_none());
    rig.report(3, 16, false);
    event(&*keys, "forward", KeyChange::Down);
    lock(&rig.device.firmware).linked = false;
    assert_eq!(meter.read(&limit()).unwrap().len(), 1);
    assert!(rig.own());
    event(&*keys, "forward", KeyChange::Up);
    assert!(keys.next_key(&limit()).unwrap_err().is_lost());
    rig.report(3, 16, false);
    lock(&rig.device.firmware).linked = true;
    assert!(keys.next_key(&Limit::time_only(Duration::from_millis(250))).unwrap().is_none());
    rig.report(3, 16, false);
    event(&*keys, "forward", KeyChange::Down);
}

#[test]
fn interrupted_se_takeover_always_returns_buttons_and_does_not_enable_software_dpi() {
    let rig = Mouse::new(WIRED);
    let meter = rig.meter(&Options::new());
    for index in 1..=9 {
        let stop = Stop::new();
        let mut device = lock(&rig.device.firmware);
        device.board.stop = Some((device.board.count + index, stop.clone()));
        drop(device);
        let limit = Limit::new(Duration::from_secs(1), &stop);
        assert_eq!(meter.set_option("software", &Switch(true), &limit).unwrap_err().fault, Fault::Stopped);
        assert_eq!(meter.options().iter().find(|o| o.id == "software").unwrap().value, Switch(false));
        assert!(rig.own());
        assert_eq!(rig.device.reports().last(), Some(&padded(&[7, 4, 1])));
    }
}

#[test]
fn identity_or_input_failure_never_leaves_the_mouse_in_software_mode() {
    let rig = Mouse::new(WIRED);
    lock(&rig.device.firmware).wrong_pid = true;
    assert!(Family::<dyn KeyDevice>::open(&rig.family, &rig.id, &Options::new(), &limit()).is_err());
    let meter = rig.meter(&Options::from([("software".into(), Switch(true))]));
    assert_eq!(meter.read(&limit()).unwrap()[0].value, 75.0);
    assert!(meter.options().is_empty());
    assert!(rig.device.reports().is_empty());
    meter.close();

    let rig = Mouse::new(WIRED);
    let meter = rig.meter(&Options::from([("software".into(), Switch(true))]));
    assert!(rig.device.reports().is_empty());
    meter.read(&limit()).unwrap();
    assert!(!rig.own());
    rig.input.inject(vec![3, 0]);
    soon(|| rig.own());
    assert!(meter.read(&limit()).unwrap_err().is_lost());
}

#[test]
fn k66_has_verified_polling_only_and_never_enters_software_mode() {
    let world = Arc::new(World::new());
    let pid = 0x1b41;
    let family = LegacyFamily::new(world.clone());
    world.plug(HidInfo { usage_page: 0xff42, path: "wrong".into(), ..descriptor(pid) }, Sim::new(pid));
    assert!(Family::<dyn MeterDevice>::find(&family).unwrap().is_empty());
    let device = world.plug(descriptor(pid), Sim::new(pid));
    world.plug(input(pid), Buttons);
    assert!(Family::<dyn LightingDevice>::find(&family).unwrap().is_empty());
    assert!(Family::<dyn KeyDevice>::find(&family).unwrap().is_empty());
    let found = Family::<dyn MeterDevice>::find(&family).unwrap();
    assert_eq!(found.len(), 1);
    let open =
        || Family::<dyn MeterDevice>::open(&family, &found[0].id, &Options::from([("polling".into(), Choice("125".into()))]), &limit());
    device.fault(Damage::Wrong { at: 21, byte: 0xc1 });
    assert!(open().is_err());
    device.fault(Damage::Wrong { at: 17, byte: 3 });
    assert!(open().is_err());
    let meter = open().unwrap().unwrap();
    assert_eq!(meter.kind(), Some(DeviceKind::Keyboard));
    assert_eq!(meter.options()[0].value, Choice("1000".into()));
    assert!(meter.read(&limit()).unwrap().is_empty());
    assert!(meter.set_option("polling", &Choice("2000".into()), &limit()).is_err());
    meter.set_option("polling", &Choice("125".into()), &limit()).unwrap();
    meter.set_option("polling", &Choice("125".into()), &limit()).unwrap();
    assert_eq!(lock(&device.firmware).kept, 1);
    assert!(device.reports().iter().all(|p| p == &padded(&[0x0e, 1]) || p == &padded(&[7, 0x0a, 0, 0, 8])));
    device.unplug();
    assert!(meter.read(&limit()).unwrap_err().is_lost());
    meter.close();
    assert_eq!(device.open_count(), 0);
}

#[test]
fn k66_can_read_the_polling_interval_without_an_interrupt_input() {
    let pid = 0x1b41;
    let world = Arc::new(World::new());
    let family = LegacyFamily::new(world.clone());
    for (index, (input_len, output_len, feature_len)) in [(0, 65, 64), (0, 64, 65), (64, 65, 65)].into_iter().enumerate() {
        world.plug(HidInfo { path: format!("wrong-{index}"), input_len, output_len, feature_len, ..descriptor(pid) }, Sim::new(pid));
    }
    assert!(Family::<dyn MeterDevice>::find(&family).unwrap().is_empty());
    let device = world.plug(HidInfo { input_len: 0, feature_len: 65, ..descriptor(pid) }, Sim::new(pid));
    let found = Family::<dyn MeterDevice>::find(&family).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(device.open_count(), 0);
    let open = || Family::<dyn MeterDevice>::open(&family, &found[0].id, &Options::new(), &limit());
    lock(&device.firmware).pid = 0x1b40;
    assert!(open().is_err());
    lock(&device.firmware).pid = pid;
    let meter = open().unwrap().unwrap();
    assert_eq!(meter.options().len(), 1);
    assert_eq!(meter.options()[0].value, Choice("1000".into()));
    lock(&device.firmware).period = 2;
    assert!(meter.read(&limit()).unwrap().is_empty());
    assert_eq!(meter.options()[0].value, Choice("500".into()));
    lock(&device.firmware).period = 3;
    assert!(meter.set_option("polling", &Choice("250".into()), &limit()).is_err());
    assert!(device.reports().is_empty());
    lock(&device.firmware).period = 2;
    meter.set_option("polling", &Choice("250".into()), &limit()).unwrap();
    assert_eq!(device.reports(), [padded(&[7, 0x0a, 0, 0, 4])]);
    assert_eq!(lock(&device.firmware).kept, 1);
    meter.close();
    assert_eq!(device.open_count(), 0);
}
