// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{
    device::{DeviceError, DeviceResult},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Times are relative to creation of the world. Tests advance time explicitly, so even long
/// firmware timeouts and replies sent while no client is asking cost no wall clock time.
pub trait Firmware: Send + 'static {
    fn report(&mut self, bytes: &[u8], now: Duration) -> Vec<Vec<u8>>;
    fn tick(&mut self, _now: Duration) -> Vec<Vec<u8>> {
        vec![]
    }
    fn get_feature(&mut self, _bytes: &mut [u8], _now: Duration) -> DeviceResult<()> {
        panic!("unexpected get feature")
    }
    fn set_feature(&mut self, _bytes: &[u8], _now: Duration) -> DeviceResult<()> {
        panic!("unexpected set feature")
    }
}

impl<F: Firmware> Firmware for Arc<Mutex<F>> {
    fn report(&mut self, bytes: &[u8], now: Duration) -> Vec<Vec<u8>> {
        self.lock().unwrap().report(bytes, now)
    }
    fn tick(&mut self, now: Duration) -> Vec<Vec<u8>> {
        self.lock().unwrap().tick(now)
    }
    fn get_feature(&mut self, bytes: &mut [u8], now: Duration) -> DeviceResult<()> {
        self.lock().unwrap().get_feature(bytes, now)
    }
    fn set_feature(&mut self, bytes: &[u8], now: Duration) -> DeviceResult<()> {
        self.lock().unwrap().set_feature(bytes, now)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Fault {
    Pass,
    Late(Duration),
    Short(usize),
    Wrong { at: usize, byte: u8 },
    Double,
    Silent,
    Unplug,
    UnplugAfterRead,
}

#[derive(Clone, Default)]
pub struct World {
    clock: Arc<Mutex<Duration>>,
    devices: Arc<Mutex<Vec<Arc<Node>>>>,
}

#[derive(Default)]
struct Inbox {
    closed: AtomicBool,
    queue: Mutex<VecDeque<Vec<u8>>>,
}

struct Node {
    info: HidInfo,
    firmware: Mutex<Box<dyn Firmware>>,
    inboxes: Mutex<Vec<Weak<Inbox>>>,
    reports: Mutex<Vec<Vec<u8>>>,
    faults: Mutex<VecDeque<Fault>>,
    late: Mutex<Vec<(Duration, Vec<u8>)>>,
    online: AtomicBool,
    unplug_after_read: AtomicBool,
    clock: Arc<Mutex<Duration>>,
}

impl Node {
    fn now(&self) -> Duration {
        *self.clock.lock().unwrap()
    }
    fn broadcast(&self, report: Vec<u8>) {
        self.inboxes.lock().unwrap().retain(|entry| {
            let Some(inbox) = entry.upgrade() else {
                return false;
            };
            if inbox.closed.load(Ordering::Acquire) {
                return false;
            }
            inbox.queue.lock().unwrap().push_back(report.clone());
            true
        });
    }
    fn reply(&self, mut data: Vec<u8>) {
        let fault = self.faults.lock().unwrap().pop_front().unwrap_or(Fault::Pass);
        match fault {
            Fault::Silent => return,
            Fault::UnplugAfterRead => self.unplug_after_read.store(true, Ordering::Release),
            Fault::Unplug => {
                self.online.store(false, Ordering::Release);
                return;
            }
            Fault::Late(delay) => {
                self.late.lock().unwrap().push((self.now().saturating_add(delay), data));
                return;
            }
            Fault::Wrong { at, byte } => data[at] = byte,
            Fault::Short(n) => data.truncate(n),
            Fault::Double => self.broadcast(data.clone()),
            Fault::Pass => {}
        }
        self.broadcast(data);
    }
    fn tick(&self, now: Duration) {
        if !self.online.load(Ordering::Acquire) {
            return;
        }
        let mut late = self.late.lock().unwrap();
        late.sort_by_key(|(due, _)| *due);
        let n = late.partition_point(|(due, _)| *due <= now);
        for (_, data) in late.drain(..n) {
            self.broadcast(data);
        }
        drop(late);
        let unsolicited = self.firmware.lock().unwrap().tick(now);
        for r in unsolicited {
            self.broadcast(r);
        }
    }
}

/// A stable test handle. A replug is a fresh `world.plug`, so old connections stay dead.
pub struct Plug<F> {
    pub firmware: Arc<Mutex<F>>,
    node: Arc<Node>,
}

impl<F> Plug<F> {
    pub fn info(&self) -> &HidInfo {
        &self.node.info
    }
    pub fn unplug(&self) {
        self.node.online.store(false, Ordering::Release);
    }
    pub fn fault(&self, fault: Fault) {
        self.node.faults.lock().unwrap().push_back(fault);
    }
    pub fn inject(&self, report: Vec<u8>) {
        self.node.broadcast(report);
    }
    pub fn reports(&self) -> Vec<Vec<u8>> {
        self.node.reports.lock().unwrap().clone()
    }
    pub fn clear(&self) {
        self.node.reports.lock().unwrap().clear();
    }
    pub fn open_count(&self) -> usize {
        self.node.inboxes.lock().unwrap().iter().filter_map(Weak::upgrade).filter(|b| !b.closed.load(Ordering::Acquire)).count()
    }
}

/// A vendor collection, using Windows lengths including report id.
pub fn info(product_id: u16, serial: &str, len: usize) -> HidInfo {
    HidInfo {
        path: format!("test-{product_id:04X}-{serial}"),
        vendor_id: 0x1b1c,
        product_id,
        interface: Some(0),
        usage_page: 0xff42,
        usage: 1,
        input_len: len,
        output_len: len,
        feature_len: 0,
        serial: Some(serial.into()),
    }
}

impl World {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn now(&self) -> Duration {
        *self.clock.lock().unwrap()
    }
    pub fn advance(&self, by: Duration) {
        let now = {
            let mut time = self.clock.lock().unwrap();
            *time = time.saturating_add(by);
            *time
        };
        let nodes = self.devices.lock().unwrap().clone();
        for node in nodes {
            node.tick(now);
        }
    }
    pub fn plug<F: Firmware>(&self, info: HidInfo, firmware: F) -> Plug<F> {
        let firmware = Arc::new(Mutex::new(firmware));
        let node = Arc::new(Node {
            info,
            firmware: Mutex::new(Box::new(firmware.clone())),
            inboxes: Mutex::default(),
            reports: Mutex::default(),
            faults: Mutex::default(),
            late: Mutex::default(),
            online: AtomicBool::new(true),
            unplug_after_read: AtomicBool::new(false),
            clock: self.clock.clone(),
        });
        self.devices.lock().unwrap().push(node.clone());
        Plug { firmware, node }
    }
}

impl HidSystem for World {
    fn enumerate(&self, vendor_id: u16) -> DeviceResult<Vec<HidInfo>> {
        Ok(self
            .devices
            .lock()
            .unwrap()
            .iter()
            .filter(|n| n.online.load(Ordering::Acquire) && n.info.vendor_id == vendor_id)
            .map(|n| n.info.clone())
            .collect())
    }
    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        let node = self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|n| n.online.load(Ordering::Acquire) && n.info == *info)
            .cloned()
            .ok_or_else(|| DeviceError::lost("The test device is unplugged."))?;
        let inbox = Arc::new(Inbox::default());
        node.inboxes.lock().unwrap().push(Arc::downgrade(&inbox));
        Ok(Box::new(Connection { node, inbox }))
    }
}

struct Connection {
    node: Arc<Node>,
    inbox: Arc<Inbox>,
}
impl Connection {
    fn check(&self) -> DeviceResult<()> {
        if self.inbox.closed.load(Ordering::Acquire) || !self.node.online.load(Ordering::Acquire) {
            return Err(DeviceError::lost("The test connection is closed."));
        }
        Ok(())
    }
}
impl HidConnection for Connection {
    fn info(&self) -> &HidInfo {
        &self.node.info
    }
    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.check()?;
        limit.check()?;
        assert_eq!(report.len(), self.info().output_len);
        self.node.reports.lock().unwrap().push(report.to_vec());
        let answers = self.node.firmware.lock().unwrap().report(report, self.node.now());
        for reply in answers {
            self.node.reply(reply);
        }
        self.check()
    }
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        self.check()?;
        limit.check()?;
        let data = self.inbox.queue.lock().unwrap().pop_front().ok_or_else(|| DeviceError::timeout("No test reply."))?;
        report[..data.len()].copy_from_slice(&data);
        if self.node.unplug_after_read.swap(false, Ordering::AcqRel) {
            self.node.online.store(false, Ordering::Release);
        }
        Ok(data.len())
    }
    fn set_feature(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.check()?;
        limit.check()?;
        assert_eq!(report.len(), self.info().feature_len);
        self.node.firmware.lock().unwrap().set_feature(report, self.node.now())
    }
    fn get_feature(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<()> {
        self.check()?;
        limit.check()?;
        assert_eq!(report.len(), self.info().feature_len);
        self.node.firmware.lock().unwrap().get_feature(report, self.node.now())
    }
    fn discard_input(&self) -> DeviceResult<()> {
        self.check()?;
        self.inbox.queue.lock().unwrap().clear();
        Ok(())
    }
    fn close(&self) {
        self.inbox.closed.store(true, Ordering::Release);
    }
}
