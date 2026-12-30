// SPDX-License-Identifier: GPL-3.0-or-later
// Sample data from liquidctl tests/test_commander_pro.py, GPL-3.0-or-later.
// Probe 3 and fans 4 to 6 were absent in that sample. Their readings are synthetic.
// Errors from Linux drivers/hwmon/corsair-cpro.c, GPL-2.0-or-later.
use nocue_core::{
    device::{CoolerRescue, CoolingDevice, DeviceError, DeviceResult, Duties, Family, LightingDevice},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
    option::{OptionValue, Options},
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use crate::{CommanderPros, LightingNodes, commander};

pub fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(3))
}

pub fn duties(duty: u8) -> Duties {
    (1..=3).map(|i| (i, duty)).collect()
}

/// The default fan map has two DC fans and one PWM fan on the first three ports.
pub fn rescue_requests() -> Vec<Vec<u8>> {
    (0..6).map(|i| vec![0x23, i, 100]).chain([vec![0x20], vec![0x22, 0], vec![0x22, 1], vec![0x22, 2]]).collect()
}

pub fn options(port: u8, kind: &str, count: i32) -> Options {
    Options::from([
        (format!("port{port}.kind"), OptionValue::Choice(kind.into())),
        (format!("port{port}.count"), OptionValue::Number(count)),
    ])
}

pub struct Rig {
    pub name: String,
    pub hid: Arc<System>,
    pub nodes: LightingNodes,
    pub commanders: CommanderPros,
}

impl Rig {
    pub fn new(pid: u16) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(r"Local\noCue-nodes-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let info = HidInfo {
            path: "private".into(),
            vendor_id: 0x1b1c,
            product_id: pid,
            interface: Some(0),
            usage_page: 0xffc0,
            usage: 1,
            input_len: 17,
            output_len: 65,
            feature_len: 0,
            serial: Some("abc".into()),
        };
        let hid = Arc::new(System {
            infos: Mutex::new(vec![info]),
            controller: Arc::new(Controller {
                fans: Mutex::new([1, 1, 2, 0, 0, 0]),
                probes: Mutex::new([1, 1, 0, 1]),
                duties: Mutex::new([30; 6]),
                listeners: Mutex::default(),
                software: Mutex::new([false; 2]),
            }),
            handles: Mutex::default(),
            filter: Mutex::default(),
        });
        let nodes = LightingNodes::with_mutex(hid.clone(), &name);
        let commanders = commander::with_mutex(hid.clone(), &name);
        Self { hid, nodes, commanders, name }
    }

    pub fn permit(&self) {
        self.commanders.permit(Some(&[("commander-pro:abc".into(), true)].into()));
    }

    pub fn cooler(&self, options: &Options) -> Arc<dyn CoolingDevice> {
        self.permit();
        self.commanders.open("commander-pro:abc", options, &limit()).unwrap().unwrap()
    }

    pub fn lamp(&self, options: &Options) -> Arc<dyn LightingDevice> {
        self.nodes.open("lighting-node:abc", options, &limit()).unwrap().unwrap()
    }

    pub fn first(&self) -> Arc<Handle> {
        self.hid.handles.lock().unwrap()[0].clone()
    }

    pub fn last(&self) -> Arc<Handle> {
        self.hid.handles.lock().unwrap().last().unwrap().clone()
    }

    pub fn held(&self) -> [u8; 6] {
        *self.hid.controller.duties.lock().unwrap()
    }
}

pub struct Controller {
    pub fans: Mutex<[u8; 6]>,
    pub probes: Mutex<[u8; 4]>,
    pub duties: Mutex<[u8; 6]>,
    pub software: Mutex<[bool; 2]>,
    listeners: Mutex<Vec<Weak<Handle>>>,
}

type Filter = Arc<dyn Fn(&Handle, &[u8], &mut Vec<u8>) + Send + Sync>;

pub struct System {
    pub infos: Mutex<Vec<HidInfo>>,
    pub controller: Arc<Controller>,
    pub handles: Mutex<Vec<Arc<Handle>>>,
    pub filter: Mutex<Option<Filter>>,
}

impl HidSystem for System {
    fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
        assert_eq!(vendor, 0x1b1c);
        Ok(self.infos.lock().unwrap().clone())
    }

    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        let h = Arc::new(Handle {
            info: info.clone(),
            controller: self.controller.clone(),
            closed: AtomicBool::new(false),
            unplugged: AtomicBool::new(false),
            sent: Mutex::default(),
            input: Mutex::default(),
            filter: Mutex::new(self.filter.lock().unwrap().clone()),
        });
        self.handles.lock().unwrap().push(h.clone());
        self.controller.listeners.lock().unwrap().push(Arc::downgrade(&h));
        Ok(Box::new(Connection(h)))
    }
}

pub struct Handle {
    info: HidInfo,
    controller: Arc<Controller>,
    pub closed: AtomicBool,
    pub unplugged: AtomicBool,
    sent: Mutex<Vec<Vec<u8>>>,
    input: Mutex<VecDeque<Vec<u8>>>,
    filter: Mutex<Option<Filter>>,
}

impl Handle {
    pub fn intercept(&self, f: impl Fn(&Handle, &[u8], &mut Vec<u8>) + Send + Sync + 'static) {
        *self.filter.lock().unwrap() = Some(Arc::new(f));
    }

    pub fn sent(&self) -> Vec<Vec<u8>> {
        self.sent.lock().unwrap().clone()
    }
    pub fn clear(&self) {
        self.sent.lock().unwrap().clear();
    }
    pub fn queue(&self, reply: Vec<u8>) {
        self.input.lock().unwrap().push_back(reply);
    }
    pub fn commands(&self) -> Vec<u8> {
        self.sent().iter().map(|q| q[0]).collect()
    }

    fn check(&self) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) || self.unplugged.load(Ordering::Acquire) {
            Err(DeviceError::lost("Removed."))
        } else {
            Ok(())
        }
    }

    fn reply(&self, data: &[u8]) -> Vec<u8> {
        assert_eq!(data.len(), self.info.output_len);
        assert_eq!(data[0], 0);
        let q = &data[1..];
        let mut r = vec![0; 17];
        let c = &self.controller;
        let port = usize::from(q[1]);
        if q[0] < 0x30 {
            assert!(matches!(self.info.product_id, 0x0c10 | 0x1d00));
        }
        let used = match q[0] {
            0x02 => {
                r[2..5].copy_from_slice(&[0, 9, 212]);
                1
            }
            0x10 => {
                r[2..6].copy_from_slice(&*c.probes.lock().unwrap());
                1
            }
            0x11 => {
                if c.probes.lock().unwrap()[port] == 1 {
                    r[2..4].copy_from_slice(&[2691_i16, 2922, -125, 2574][port].to_be_bytes());
                } else {
                    r[1] = 0x11;
                }
                2
            }
            0x12 => {
                r[2..4].copy_from_slice(&[12066_u16, 4965, 3359][port].to_be_bytes());
                2
            }
            0x20 => {
                r[2..8].copy_from_slice(&*c.fans.lock().unwrap());
                1
            }
            0x21 => {
                assert_ne!(c.fans.lock().unwrap()[port], 0);
                r[2..4].copy_from_slice(&[940_u16, 939, 987, 0, 1570, 4000][port].to_be_bytes());
                2
            }
            0x22 => {
                if c.fans.lock().unwrap()[port] == 2 {
                    r[2] = c.duties.lock().unwrap()[port];
                } else {
                    r[1] = 0x12;
                }
                2
            }
            0x23 => {
                assert!(q[2] <= 100);
                if c.fans.lock().unwrap()[port] == 0 {
                    assert_eq!(q[2], 100, "only rescue can address an empty port");
                }
                c.duties.lock().unwrap()[port] = q[2];
                3
            }
            0x38 => {
                if matches!(self.info.product_id, 0x0c1a | 0x0c1e) {
                    assert_eq!(port, 0);
                }
                assert!(matches!(q[2], 1 | 2));
                c.software.lock().unwrap()[port] = q[2] == 2;
                3
            }
            0x32 => {
                assert!(c.software.lock().unwrap()[port]);
                assert!((1..=50).contains(&q[3]) && q[4] < 3);
                assert!(usize::from(q[2]) + usize::from(q[3]) <= 204);
                5 + usize::from(q[3])
            }
            0x33 => {
                assert_eq!(q[1], 0xff);
                2
            }
            _ => panic!("stored, forbidden or unknown command {:02x}", q[0]),
        };
        assert!(q[used..].iter().all(|&v| v == 0));
        self.sent.lock().unwrap().push(q[..used].to_vec());
        r
    }
}

struct Connection(Arc<Handle>);
impl HidConnection for Connection {
    fn info(&self) -> &HidInfo {
        &self.0.info
    }
    fn write(&self, data: &[u8], limit: &Limit) -> DeviceResult<()> {
        let h = &self.0;
        h.check()?;
        limit.check()?;
        let mut r = h.reply(data);
        let filter = h.filter.lock().unwrap().clone();
        if let Some(filter) = filter {
            filter(h, &data[1..], &mut r);
        }
        if !r.is_empty() {
            for listener in h.controller.listeners.lock().unwrap().iter().filter_map(Weak::upgrade) {
                if !listener.closed.load(Ordering::Acquire) {
                    listener.queue(r.clone());
                }
            }
        }
        Ok(())
    }

    fn read(&self, data: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        self.0.check()?;
        limit.check()?;
        let reply = self.0.input.lock().unwrap().pop_front().ok_or_else(|| DeviceError::timeout("No reply."))?;
        data[..reply.len()].copy_from_slice(&reply);
        Ok(reply.len())
    }

    fn discard_input(&self) -> DeviceResult<()> {
        self.0.check()?;
        self.0.input.lock().unwrap().clear();
        Ok(())
    }
    fn close(&self) {
        self.0.closed.store(true, Ordering::Release);
    }
    fn get_feature(&self, _: &mut [u8], _: &Limit) -> DeviceResult<()> {
        panic!("unexpected feature")
    }
    fn set_feature(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        panic!("unexpected feature")
    }
}
