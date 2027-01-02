// SPDX-License-Identifier: GPL-3.0-or-later
use crate::CommanderCores;
use nocue_core::{
    device::{CoolerRescue, CoolingDevice, DeviceError, DeviceResult, Duties, Family, Handback, Which},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
    option::Options,
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

pub fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(4))
}
pub fn duties(pump: u8, fans: u8) -> Duties {
    (0..7).rev().map(|index| (index, if index == 0 { pump } else { fans })).collect()
}
pub fn unique_name() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!(r"Local\noCue-cooler-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

pub fn hex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2));
    text.as_bytes().as_chunks::<2>().0.iter().map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap()).collect()
}

type Packets = BTreeMap<String, (Vec<u8>, Vec<u8>)>;
fn fixture() -> Packets {
    static FIXTURE: OnceLock<Packets> = OnceLock::new();
    FIXTURE
        .get_or_init(|| {
            let text = include_str!("../../../../tests/fixtures/commander-core-fw2.0.19.json");
            let data: serde_json::Value = serde_json::from_str(text).unwrap();
            data.as_object()
                .unwrap()
                .iter()
                .map(|(k, entry)| (k.to_string(), (hex(entry["send"].as_str().unwrap()), hex(entry["recv"].as_str().unwrap()))))
                .collect()
        })
        .clone()
}

pub struct Controller {
    pub info: HidInfo,
    pub mode: AtomicU8,
    pub ignore_mode: AtomicBool,
    packets: Mutex<Packets>,
    listeners: Mutex<Vec<Weak<Handle>>>,
}

impl Controller {
    pub fn new(pid: u16, serial: &str) -> Arc<Self> {
        Self::at(&format!("fake-{serial}"), pid, serial)
    }
    pub fn at(path: &str, pid: u16, serial: &str) -> Arc<Self> {
        let len = if pid == 0x0c1c { 97 } else { 65 };
        let info = HidInfo {
            path: path.into(),
            vendor_id: 0x1b1c,
            product_id: pid,
            interface: Some(0),
            usage_page: 0xff42,
            usage: 1,
            input_len: len,
            output_len: len,
            feature_len: 0,
            serial: Some(serial.into()),
        };
        Arc::new(Self {
            info,
            mode: AtomicU8::new(1),
            ignore_mode: AtomicBool::new(false),
            packets: Mutex::new(fixture()),
            listeners: Mutex::default(),
        })
    }
    pub fn mode(&self) -> u8 {
        self.mode.load(Ordering::SeqCst)
    }
    pub fn edit(&self, name: &str, change: impl FnOnce(&mut [u8])) {
        change(&mut self.packets.lock().unwrap().get_mut(name).unwrap().1);
    }
    pub fn payload(&self, name: &str) -> Vec<u8> {
        self.packets.lock().unwrap()[name].1.clone()
    }
    pub fn temp(&self, tenths: i16) {
        self.edit("temps.read", |p| p[7..9].copy_from_slice(&tenths.to_le_bytes()));
    }
    fn respond(&self, name: &str, request: &[u8], reply: &mut [u8]) {
        let packets = self.packets.lock().unwrap();
        let (sent, received) = &packets[name];
        assert!(request.starts_with(sent), "{name}: {request:x?}");
        assert!(request[sent.len()..].iter().all(|b| *b == 0));
        reply[1..=received.len()].copy_from_slice(received);
    }
}

pub type Filter = Arc<dyn Fn(&Handle, &[u8], &mut Vec<u8>) + Send + Sync>;
#[derive(Default)]
pub struct FakeHid {
    pub controllers: Mutex<Vec<Arc<Controller>>>,
    pub extras: Mutex<Vec<HidInfo>>,
    handles: Mutex<Vec<Arc<Handle>>>,
    pub on_enumerate: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    pub enumerations: AtomicUsize,
    pub filter: Mutex<Option<Filter>>,
    /// For every handle that is opened from now on.
    pub on_close: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}
impl FakeHid {
    pub fn opened(&self) -> Vec<Arc<Handle>> {
        self.handles.lock().unwrap().clone()
    }
    pub fn first(&self) -> Arc<Handle> {
        self.opened()[0].clone()
    }
}

impl HidSystem for FakeHid {
    fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
        assert_eq!(vendor, 0x1b1c);
        self.enumerations.fetch_add(1, Ordering::Relaxed);
        let hook = self.on_enumerate.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook();
        }
        let mut result = self.extras.lock().unwrap().clone();
        result.extend(self.controllers.lock().unwrap().iter().map(|c| c.info.clone()));
        Ok(result)
    }
    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        let controller =
            self.controllers.lock().unwrap().iter().find(|c| &c.info == info).cloned().ok_or_else(|| DeviceError::lost("Removed."))?;
        let handle = Arc::new(Handle {
            controller: controller.clone(),
            endpoints: Mutex::default(),
            input: Mutex::default(),
            reports: Mutex::default(),
            closed: AtomicBool::new(false),
            unplugged: AtomicBool::new(false),
            is_last: AtomicBool::new(false),
            discards: AtomicUsize::new(0),
            wait_for_timeout: AtomicBool::new(false),
            foreign: AtomicBool::new(false),
            writes: Mutex::default(),
            filter: Mutex::new(self.filter.lock().unwrap().clone()),
            on_close: self.on_close.lock().unwrap().clone(),
        });
        self.handles.lock().unwrap().push(handle.clone());
        controller.listeners.lock().unwrap().push(Arc::downgrade(&handle));
        Ok(Box::new(FakeCommanderCore(handle)))
    }
}

/// The owner of these coolers has allowed noCUE to control them, also those that nobody has tried.
fn agreed(coolers: CommanderCores) -> CommanderCores {
    coolers.permit(Some(&["ABC123", "SECOND"].map(|serial| (format!("commander-core:{serial}"), true)).into()));
    coolers
}

pub struct Rig {
    pub hid: Arc<FakeHid>,
    pub controller: Arc<Controller>,
    pub connector: CommanderCores,
    pub name: String,
}
impl Rig {
    pub fn new() -> Self {
        Self::pid(0x0c32)
    }
    pub fn pid(pid: u16) -> Self {
        let controller = Controller::new(pid, "ABC123");
        let hid = Arc::new(FakeHid::default());
        hid.controllers.lock().unwrap().push(controller.clone());
        let name = unique_name();
        let connector = agreed(crate::model::with_mutex(hid.clone(), &name));
        Self { controller, hid, connector, name }
    }
    /// The connector of another process, on the same shared mutex.
    pub fn connector_for(&self, hid: Arc<dyn HidSystem>) -> CommanderCores {
        agreed(crate::model::with_mutex(hid, &self.name))
    }
    /// Another program holds the shared mutex.
    pub fn hold_mutex(&self, time: Duration) {
        let mutex = nocue_hid::SharedMutex::new(&self.name);
        let _held = mutex.acquire(Duration::from_secs(2), &limit(), &AtomicBool::new(false));
        std::thread::sleep(time);
    }
    /// The first one that is there.
    pub fn open(&self, limit: &Limit) -> DeviceResult<Option<Arc<dyn CoolingDevice>>> {
        let found = self.connector.find()?;
        found.first().map_or(Ok(None), |first| self.connector.open(&first.id, &Options::new(), limit))
    }
    pub fn connect(&self) -> Arc<dyn CoolingDevice> {
        self.open(&limit()).unwrap().unwrap()
    }
    /// Asks again until it has worked or the time is over, as the host does.
    pub fn hand_back(&self, which: Which, time: Duration) -> Handback {
        let start = Instant::now();
        loop {
            let result = self.connector.hand_back(which, &Limit::time_only(time.saturating_sub(start.elapsed())));
            if matches!(result, Handback::Done { .. } | Handback::Controlled) || start.elapsed() >= time {
                return result;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    /// Another program that controls this cooler, for as long as it goes on asking.
    pub fn other_program(&self, controller: &Controller) -> OtherProgram {
        controller.mode.store(2, Ordering::SeqCst);
        let connection = self.hid.open(&controller.info).unwrap();
        for handle in self.hid.opened().iter().rev().take(1) {
            handle.foreign.store(true, Ordering::SeqCst);
        }
        OtherProgram(connection)
    }
}

pub struct OtherProgram(Box<dyn HidConnection>);
impl OtherProgram {
    /// Reads the temperatures, as iCUE does every second.
    pub fn ask(&self) {
        for command in [&[5, 1, 1, 0x21][..], &[0x0d, 1, 0x21], &[8, 1], &[5, 1, 1, 0x21]] {
            self.say(command);
        }
    }
    pub fn say(&self, command: &[u8]) {
        let mut question = vec![0; self.0.info().output_len];
        question[1] = 8;
        question[2..2 + command.len()].copy_from_slice(command);
        // It could have been unplugged.
        let _ = self.0.write(&question, &limit()).and_then(|()| self.0.discard_input());
    }
}

pub struct Handle {
    controller: Arc<Controller>,
    endpoints: Mutex<[u8; 2]>,
    input: Mutex<VecDeque<Vec<u8>>>,
    reports: Mutex<Vec<Vec<u8>>>,
    pub closed: AtomicBool,
    pub unplugged: AtomicBool,
    /// One more reply gets through, and then it is unplugged.
    pub is_last: AtomicBool,
    pub discards: AtomicUsize,
    pub wait_for_timeout: AtomicBool,
    foreign: AtomicBool,
    pub writes: Mutex<Vec<u8>>,
    pub filter: Mutex<Option<Filter>>,
    on_close: Option<Arc<dyn Fn() + Send + Sync>>,
}
impl Handle {
    pub fn intercept(&self, filter: impl Fn(&Self, &[u8], &mut Vec<u8>) + Send + Sync + 'static) {
        *self.filter.lock().unwrap() = Some(Arc::new(filter));
    }
    pub fn queue(&self, report: Vec<u8>) {
        self.input.lock().unwrap().push_back(report);
    }
    pub fn sent(&self) -> Vec<Vec<u8>> {
        self.reports.lock().unwrap().clone()
    }
    /// Opened by another program.
    pub fn is_foreign(&self) -> bool {
        self.foreign.load(Ordering::SeqCst)
    }
    pub fn belongs_to(&self, controller: &Controller) -> bool {
        std::ptr::eq(&*self.controller, controller)
    }
    pub fn set_mode(&self, mode: u8) {
        self.controller.mode.store(mode, Ordering::SeqCst);
    }
    pub fn commands(&self) -> Vec<u8> {
        self.sent().iter().map(|q| q[2]).collect()
    }
    /// A write that was acknowledged but has no effect.
    pub fn undo_duties(&self, fans: u8) {
        self.controller.edit("duty.read", |p| {
            for i in 1..7 {
                p[8 + 4 * i] = fans;
            }
        });
    }
    pub fn clear(&self) {
        self.reports.lock().unwrap().clear();
        self.writes.lock().unwrap().clear();
    }
    fn check(&self) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) || self.unplugged.load(Ordering::Acquire) {
            Err(DeviceError::lost("The fake device was removed."))
        } else {
            Ok(())
        }
    }
    fn reply(&self, q: &[u8]) -> Vec<u8> {
        fn name(ep: u8) -> &'static str {
            match ep {
                0x17 => "speeds",
                0x18 => "duty",
                0x1a => "connected",
                0x20 => "leds",
                0x21 => "temps",
                _ => panic!("unexpected endpoint {ep:x}"),
            }
        }
        let c = &self.controller;
        let mut r = vec![0; c.info.input_len];
        r[2] = q[1];
        let mut ep = self.endpoints.lock().unwrap();
        match q[1] {
            1 => {
                assert_eq!(&q[2..4], [3, 0]);
                assert!(matches!(q[4], 1 | 2));
                if !c.ignore_mode.load(Ordering::Relaxed) {
                    c.mode.store(q[4], Ordering::SeqCst);
                }
                ep.fill(0); // Mode switches preserve the previous software duties.
            }
            2 => {
                c.respond(&format!("prop_{:02x}", q[2]), q, &mut r);
                if q[2] == 3 {
                    r[4] = c.mode();
                }
            }
            _ if c.mode() == 1 => r[3] = 3,
            5 => {
                if q[3] == 0 {
                    assert_eq!(q[2], 1);
                    assert!(q[4..].iter().all(|&v| v == 0));
                } else {
                    c.respond(&format!("{}.close", name(q[4])), q, &mut r);
                }
                ep[q[3] as usize] = 0;
            }
            0x0d => {
                if q[3] == 0x22 {
                    assert_eq!(q[2], 0);
                } else {
                    c.respond(&format!("{}.open", name(q[3])), q, &mut r);
                }
                let target = &mut ep[q[2] as usize];
                if *target != 0 {
                    r[3] = 3;
                } else {
                    *target = q[3];
                }
            }
            8 => c.respond(&format!("{}.read", name(ep[1])), q, &mut r),
            6 | 7 => {
                let target = ep[q[2] as usize];
                self.writes.lock().unwrap().push(target);
                assert!(matches!(target, 0x18 | 0x22));
                if target == 0x18 {
                    assert_eq!(q[1], 6);
                    assert_eq!(u16::from_le_bytes([q[3], q[4]]), 3 + u16::from(q[9]) * 4);
                    assert_eq!(&q[5..9], [0, 0, 7, 0]);
                    c.edit("duty.read", |p| {
                        for duty in q[10..].as_chunks::<4>().0.iter().take(usize::from(q[9])) {
                            let pos = 6 + 4 * usize::from(duty[0]);
                            p[pos..pos + 4].copy_from_slice(duty);
                        }
                    });
                }
            }
            _ => panic!("unexpected command {:02x}", q[1]),
        }
        r
    }
}

struct FakeCommanderCore(Arc<Handle>);
impl HidConnection for FakeCommanderCore {
    fn info(&self) -> &HidInfo {
        &self.0.controller.info
    }
    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        let h = &self.0;
        h.check()?;
        limit.check()?;
        assert_eq!(report.len(), self.info().output_len);
        assert_eq!(&report[..2], [0, 8]);
        h.reports.lock().unwrap().push(report.to_vec());
        let mut reply = h.reply(&report[1..]);
        let filter = h.filter.lock().unwrap().clone();
        if let Some(filter) = filter {
            filter(h, report, &mut reply);
        }
        if !reply.is_empty() {
            for listener in h.controller.listeners.lock().unwrap().iter().filter_map(Weak::upgrade) {
                if !listener.closed.load(Ordering::Acquire) {
                    listener.queue(reply.clone());
                }
            }
        }
        Ok(())
    }
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        self.0.check()?;
        limit.check()?;
        let reply = self.0.input.lock().unwrap().pop_front();
        let Some(reply) = reply else {
            if self.0.wait_for_timeout.load(Ordering::Acquire) {
                std::thread::sleep(limit.remaining());
            }
            return Err(DeviceError::timeout("No reply."));
        };
        report[..reply.len()].copy_from_slice(&reply);
        self.0.unplugged.fetch_or(self.0.is_last.load(Ordering::Acquire), Ordering::AcqRel);
        Ok(reply.len())
    }
    fn set_feature(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        panic!("unexpected feature report")
    }
    fn get_feature(&self, _: &mut [u8], _: &Limit) -> DeviceResult<()> {
        panic!("unexpected feature report")
    }
    fn discard_input(&self) -> DeviceResult<()> {
        self.0.check()?;
        self.0.discards.fetch_add(1, Ordering::Relaxed);
        self.0.input.lock().unwrap().clear();
        Ok(())
    }
    fn close(&self) {
        if let Some(hook) = &self.0.on_close {
            hook();
        }
        self.0.closed.store(true, Ordering::Release);
    }
}
