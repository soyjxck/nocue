// SPDX-License-Identifier: GPL-3.0-or-later
// Captures and MockPsu from liquidctl tests/test_corsair_hid_psu.py, GPL-3.0-or-later (issue #300).
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
    time::Duration,
};

use nocue_core::{
    device::{DeviceError, DeviceResult, Family, MeterDevice},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
    option::Options,
};
use nocue_hid::SharedMutex;

use crate::PsuFamily;

pub fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(3))
}

pub struct Rig {
    pub family: PsuFamily,
    pub hid: Arc<System>,
    pub shared: Arc<Fake>,
    pub name: String,
}

impl Rig {
    pub fn new(pid: u16) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(r"Local\noCue-psu-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let info = HidInfo {
            path: "private".into(),
            vendor_id: 0x1b1c,
            product_id: pid,
            interface: None,
            usage_page: 0xff00,
            usage: 1,
            input_len: 65,
            output_len: 65,
            feature_len: 0,
            serial: Some("abc".into()),
        };
        let shared = Arc::new(Fake::default());
        let hid = Arc::new(System { infos: Mutex::new(vec![info]), shared: shared.clone() });
        let family = PsuFamily { hid: hid.clone(), mutex: Arc::new(SharedMutex::new(&name)) };
        Self { family, hid, shared, name }
    }

    pub fn open(&self) -> DeviceResult<Arc<dyn MeterDevice>> {
        self.family.open("psu-hid:abc", &Options::new(), &limit()).map(Option::unwrap)
    }
}

pub struct System {
    pub infos: Mutex<Vec<HidInfo>>,
    shared: Arc<Fake>,
}

impl HidSystem for System {
    fn enumerate(&self, vendor_id: u16) -> DeviceResult<Vec<HidInfo>> {
        assert_eq!(vendor_id, 0x1b1c);
        Ok(self.infos.lock().unwrap().clone())
    }

    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        self.shared.opened.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(Handle(info.clone(), self.shared.clone())))
    }
}

type Filter = Box<dyn Fn(&Fake, [u8; 3], &mut Vec<u8>) + Send + Sync>;

pub struct Fan {
    pub manual: bool,
    pub duty: u8,
}

#[derive(Default)]
pub struct Fake {
    pub opened: AtomicUsize,
    pub closed: AtomicBool,
    pub lost: AtomicBool,
    pub page: AtomicU8,
    pub sent: Mutex<Vec<[u8; 3]>>,
    pub replies: Mutex<VecDeque<Vec<u8>>>,
    // Monitoring tests must still panic on any fan write.
    pub fan: Mutex<Option<Fan>>,
    filter: Mutex<Option<Filter>>,
}

impl Fake {
    pub fn intercept(&self, filter: impl Fn(&Fake, [u8; 3], &mut Vec<u8>) + Send + Sync + 'static) {
        *self.filter.lock().unwrap() = Some(Box::new(filter));
    }

    pub fn queue(&self, data: Vec<u8>) {
        self.replies.lock().unwrap().push_back(data);
    }

    fn check(&self) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) || self.lost.load(Ordering::Acquire) { Err(DeviceError::lost("Removed.")) } else { Ok(()) }
    }
}

struct Handle(HidInfo, Arc<Fake>);

impl HidConnection for Handle {
    fn info(&self) -> &HidInfo {
        &self.0
    }

    fn write(&self, data: &[u8], limit: &Limit) -> DeviceResult<()> {
        let fake = &self.1;
        fake.check()?;
        limit.check()?;
        assert_eq!(data.len(), 65);
        assert_eq!(data[0], 0);
        assert!(data[4..].iter().all(|&x| x == 0));
        let command = [data[1], data[2], data[3]];
        fake.sent.lock().unwrap().push(command);
        let page = usize::from(fake.page.load(Ordering::Acquire));
        let mut reply = vec![0; 65];
        reply[..3].copy_from_slice(&data[..3]);
        let sample = match command {
            [0xfe, 3, 0] => {
                reply[3..10].copy_from_slice(b"RM1000i");
                None
            }
            [2, 0, p @ 0..=2] => {
                fake.page.store(p, Ordering::Release);
                reply[3] = p;
                None
            }
            [3, 0x88, 0] => Some([0xcc, 0xf9]),
            [3, 0x89, 0] => {
                reply[2] = 0;
                None
            }
            [3, 0x8d, 0] => Some([0x86, 0xf0]),
            [3, 0x8e, 0] => Some([0x6a, 0xf0]),
            [3, 0x90, 0] => Some([0xc8, 0x03]),
            [3, 0xf0, 0] => Some([u8::from(fake.fan.lock().unwrap().as_ref().is_none_or(|f| f.manual)), 0]),
            [3, 0x3b, 0] => Some([fake.fan.lock().unwrap().as_ref().map_or(0x1b, |f| f.duty), 0]),
            [2, 0xf0, 0] | [2, 0x3b, 30..=100] => {
                let mut state = fake.fan.lock().unwrap();
                let fan = state.as_mut().expect("unexpected fan write");
                assert!(fan.manual);
                if command[1] == 0xf0 {
                    fan.manual = false;
                } else {
                    assert!(fan.duty < command[2], "duty must strictly increase");
                    fan.duty = command[2];
                }
                None
            }
            [3, 0xd8, 0] => Some([2, 0]),
            [3, 0xee, 0] => Some([0x46, 0x08]),
            // Simulated LINEAR11 limits matching the displayed HX850i values in
            // https://lkml.iu.edu/2103.2/03909.html (Wilken Gottwalt).
            [3, 0x44, 0] => Some([[0x1a, 0xd2], [0xe0, 0xd0], [0x94, 0xd0]][page]),
            [3, 0x40, 0] => Some([[0xe6, 0xd3], [0xa0, 0xd1], [0x13, 0xd1]][page]),
            [3, 0x46, 0] => Some([[85, 0], [40, 0], [40, 0]][page]),
            [3, 0x8b, 0] => Some([[0xff, 0xd2], [0x41, 0xd1], [0xd3, 0xd0]][page]),
            [3, 0x8c, 0] => Some([[0x2b, 0xf0], [0x1b, 0xe0], [0x09, 0xe0]][page]),
            [3, 0x96, 0] => Some([[0x3e, 0x08], [0x10, 0xf8], [0x03, 0xf8]][page]),
            _ => panic!("forbidden or unknown PSU command {command:x?}"),
        };
        if let Some(bytes) = sample {
            reply[3..5].copy_from_slice(&bytes);
        }
        if let Some(filter) = fake.filter.lock().unwrap().as_ref() {
            filter(fake, command, &mut reply);
        }
        if !reply.is_empty() {
            fake.queue(reply);
        }
        Ok(())
    }

    fn read(&self, data: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        self.1.check()?;
        limit.check()?;
        let r = self.1.replies.lock().unwrap().pop_front().ok_or_else(|| DeviceError::timeout("No reply."))?;
        data[..r.len()].copy_from_slice(&r);
        Ok(r.len())
    }

    fn discard_input(&self) -> DeviceResult<()> {
        self.1.check()?;
        self.1.replies.lock().unwrap().clear();
        Ok(())
    }

    fn set_feature(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        panic!("unexpected feature")
    }
    fn get_feature(&self, _: &mut [u8], _: &Limit) -> DeviceResult<()> {
        panic!("unexpected feature")
    }

    fn close(&self) {
        self.1.closed.store(true, Ordering::Release);
    }
}
