// SPDX-License-Identifier: GPL-3.0-or-later
// Samples and enable packets from liquidctl tests/test_hydro_platinum.py and
// driver/hydro_platinum.py (set_color), Jonas Malaco and contributors, GPL-3.0-or-later.
// Release packets from OpenLinkHub src/devices/elite/elite.go (shutdown),
// Nikola Jurkovic, GPL-3.0-or-later.
use crate::{Hydros, protocol::Packet, with_mutex};
use nocue_core::{
    config::CurvePoint,
    cooling::OwnRule,
    device::{CoolerRescue, CoolingDevice, DeviceError, DeviceResult, Duties, Family},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
    option::Options,
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(5))
}
pub fn duties(fans: u8, pump: u8) -> Duties {
    (0..=fans).map(|i| (i, if i == 0 { pump } else { 100 })).collect()
}
pub fn curve(points: &[(f64, u8)]) -> OwnRule {
    OwnRule::Curve(points.iter().map(|&(temperature, percent)| CurvePoint { temperature, percent }).collect())
}
pub fn rules(fans: u8) -> BTreeMap<u8, OwnRule> {
    (0..=fans).map(|i| (i, if i == 0 { OwnRule::Fixed(60) } else { curve(&[(20.0, 10), (30.0, 50), (50.0, 95), (60.0, 100)]) })).collect()
}

pub fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

// Independent polynomial division including the leading term of x^8+x^2+x+1.
pub fn check(bytes: &[u8]) -> u8 {
    let mut rem = 0u16;
    for b in bytes {
        rem = (rem ^ u16::from(*b)) << 8;
        for bit in (0..8).rev() {
            if rem & (0x100 << bit) != 0 {
                rem ^= 0x107 << bit;
            }
        }
    }
    rem as u8
}

pub fn seal(report: &mut [u8]) {
    report[64] = check(&report[2..64]);
}

const LIGHTS: [(u8, &str); 7] = [
    (1, "0101ffffffffffffffffffffffffff7f7f7f7fff00ffffffff00ffffffff00ffffffff00ffffffff00ffffffff00ffffffffffffffffffffffffffffff"),
    (2, "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f2021222324252627ffffffffffffffffffffffffffffffffffffffffff"),
    (3, "28292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4fffffffffffffffffffffffffffffffffffffffffff"),
    (2, "0a01040705060708090a0b0001020304010a07040b0a09080706050403020100010a0704010a0908ffffffffffffffffffffffffffffffffffffffffff"),
    (3, "07060504030201000c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0cffffffffffffffffffffffffffffffffffffffffff"),
    (4, "0000ff004aff0094ff00dfff00ffaa00ff157f7f00fa0006db0032d70058f600769400b400000000000000000000000000000000000000000000000000"),
    (1, "0001ffffffffffffffffffffffffff7f7f7f7f7f092007000b00ffffffff00ffffffff00ffffffff00ffffffff00ffffffffffffffffffffffffffffff"),
];

pub struct Rig {
    pub family: Hydros,
    pub hid: Arc<System>,
    pub device: Arc<Fake>,
    pub id: String,
    pub guard: String,
    pub allow_lockup: bool,
}

impl Rig {
    pub fn new(pid: u16) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let guard = format!(r"Local\noCUE-Hydro-{}-{n}", std::process::id());
        let info = HidInfo {
            vendor_id: 0x1b1c,
            product_id: pid,
            path: format!("private-hydro-{n}"),
            serial: None,
            interface: Some(0),
            usage_page: 0xff00,
            usage: 1,
            feature_len: 0,
            input_len: 65,
            output_len: 65,
        };
        let device = Arc::new(Fake::default());
        let hid = Arc::new(System { infos: Mutex::new(vec![info]), device: device.clone() });
        let family = with_mutex(hid.clone(), &guard);
        let id = family.find().unwrap()[0].id.clone();
        Self { family, hid, device, id, guard, allow_lockup: false }
    }

    pub fn permit(&self) {
        self.family.permit(Some(&[(self.id.clone(), true)].into()));
    }
    pub fn open(&self) -> DeviceResult<Arc<dyn CoolingDevice>> {
        self.permit();
        self.family.open(&self.id, &Options::new(), &limit()).map(Option::unwrap)
    }
    pub fn sends(&self) -> Vec<Packet> {
        self.device.state.lock().unwrap().sent.clone()
    }
    pub fn commands(&self) -> Vec<(u8, u8)> {
        self.sends().iter().map(|p| (p[1] & 7, p[2])).collect()
    }
    pub fn clear(&self) {
        self.device.state.lock().unwrap().sent.clear();
    }
    pub fn opens(&self) -> usize {
        self.device.opens.load(Ordering::Acquire)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if !self.allow_lockup && !thread::panicking() {
            assert!(!self.device.locked.load(Ordering::Acquire), "the Hydro locked up");
        }
    }
}

pub struct System {
    pub infos: Mutex<Vec<HidInfo>>,
    device: Arc<Fake>,
}

impl HidSystem for System {
    fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
        assert_eq!(vendor, 0x1b1c);
        Ok(self.infos.lock().unwrap().clone())
    }
    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        let fake = &self.device;
        fake.opens.fetch_add(1, Ordering::Release);
        if fake.open.swap(true, Ordering::AcqRel) {
            fake.lock_up();
        }
        Ok(Box::new(Handle { info: info.clone(), device: fake.clone(), closed: AtomicBool::new(false) }))
    }
}

type Filter = Arc<dyn Fn(&Fake, &Packet, &mut Vec<u8>) + Send + Sync>;

#[derive(Default)]
pub struct Fake {
    pub state: Mutex<State>,
    pub open: AtomicBool,
    pub locked: AtomicBool,
    pub unplugged: AtomicBool,
    opens: AtomicUsize,
    input: Mutex<VecDeque<Vec<u8>>>,
    filter: Mutex<Option<Filter>>,
}

pub struct State {
    pub sent: Vec<Packet>,
    pub count: u16,
    pub firmware: [u8; 2],
    pub pump: u8,
    pub fans: [u8; 3],
    pub lights: bool,
    pub last: Option<Instant>,
    sequence: u8,
    next_enable: usize,
    leaving: usize,
}

impl Default for State {
    fn default() -> Self {
        Self {
            sent: Vec::new(),
            count: 0,
            firmware: [0x11, 15],
            pump: 1,
            fans: [0; 3],
            lights: false,
            last: None,
            sequence: 0,
            next_enable: 0,
            leaving: 0,
        }
    }
}

impl Fake {
    pub fn intercept(&self, filter: impl Fn(&Fake, &Packet, &mut Vec<u8>) + Send + Sync + 'static) {
        *self.filter.lock().unwrap() = Some(Arc::new(filter));
    }
    pub fn queue(&self, reply: Vec<u8>) {
        self.input.lock().unwrap().push_back(reply)
    }
    fn lock_up(&self) {
        self.locked.store(true, Ordering::Release)
    }

    fn answer(&self, info: &HidInfo, q: &Packet) -> Vec<u8> {
        let mut s = self.state.lock().unwrap();
        let now = Instant::now();
        // A new session after a long, silent pause may start at one. During
        // normal traffic only the exact successor is legal, including wrap.
        let sequence = q[1] >> 3;
        let restarting =
            sequence == 1 && s.last.is_some_and(|t| t.elapsed() >= Duration::from_millis(500)) && self.opens.load(Ordering::Acquire) > 1;
        if s.last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(5))
            || check(&q[1..]) != 0
            || (!restarting && sequence != s.sequence % 31 + 1)
        {
            self.lock_up();
            return vec![];
        }
        s.sequence = sequence;
        s.last = Some(now);
        s.count = s.count.wrapping_add(1);
        s.sent.push(*q);
        let fans = match info.product_id {
            0x0c30 => 1,
            0x0c22 | 0x0c37 | 0x0c41 => 3,
            _ => 2,
        };
        let leds = match info.product_id {
            0x0c19 => 48,
            0x0c17 | 0x0c18 => 24,
            _ => 16,
        };
        let cmd = q[1] & 7;
        assert_eq!(q[0], 0x3f);
        match (cmd, q[2]) {
            (0, 0xff) => assert_eq!(&q[3..63], &[0; 60]),
            (0 | 3, 0x14) => {
                assert!(s.firmware[0] >= 0x11);
                assert_eq!(&q[3..11], &[0, 255, 5, 255, 255, 255, 255, 255]);
                assert_eq!(&q[24..30], &[0, 0, 0, 0, 0, 7]);
                assert_eq!(&q[58..63], &[0; 5]);
                if cmd == 3 {
                    assert_eq!(fans, 3);
                    assert_eq!(q[23], 255);
                } else {
                    assert!(q[23] <= 2);
                    s.pump = q[23];
                }
                for (side, (mode, start)) in [(11, 30), (17, 44)].into_iter().enumerate() {
                    let channel = if cmd == 3 { 2 + side } else { side };
                    let profile = &q[start..start + 14];
                    assert_eq!(&q[mode + 1..mode + 5], &[0; 4]);
                    if channel >= fans {
                        assert_eq!((q[mode], q[mode + 5]), (0, 0));
                        assert_eq!(profile, &[0; 14]);
                        continue;
                    }
                    match q[mode] {
                        2 => {
                            assert_eq!(q[mode + 5], 255, "no unsafe fixed fan duty");
                            assert_eq!(profile, &[0; 14]);
                        }
                        0 => {
                            assert_eq!(q[mode + 5], 0);
                            assert!(profile.as_chunks::<2>().0.iter().any(|p| p[0] <= 60 && p[1] == 255));
                            for i in (2..14).step_by(2) {
                                assert!(profile[i] >= profile[i - 2] && profile[i + 1] >= profile[i - 1]);
                            }
                        }
                        _ => panic!("forbidden fan mode"),
                    }
                    s.fans[channel] = q[mode];
                }
            }
            (1..=6, _) => {
                let matches = |i: usize| cmd == LIGHTS[i].0 && q[2..63] == hex(LIGHTS[i].1);
                if matches(0) {
                    s.next_enable = 1;
                    s.leaving = 0;
                } else if matches(3) {
                    s.leaving = 4;
                    s.next_enable = 0;
                } else if s.leaving != 0 {
                    assert!(matches(s.leaving));
                    s.leaving += 1;
                    if s.leaving == 7 {
                        s.lights = false;
                        s.leaving = 0;
                    }
                } else if s.next_enable != 0 {
                    assert!(matches(s.next_enable));
                    s.next_enable += 1;
                    if s.next_enable == 3 {
                        s.lights = true;
                        s.next_enable = 0;
                    }
                } else {
                    assert!(s.lights && (4..=6).contains(&cmd), "unrecognised lighting packet");
                    let offset = usize::from(cmd - 4) * 20;
                    assert!(offset < leds);
                    let length = (leds - offset).min(20) * 3;
                    assert!(q[2 + length..63].iter().all(|&b| b == 0));
                }
            }
            _ => panic!("forbidden command"),
        }
        let mut r = vec![0; 65];
        let body = &mut r[1..];
        body[0] = 255;
        body[1] = q[1];
        body[2..4].copy_from_slice(&s.firmware);
        body[5..7].copy_from_slice(&s.count.to_le_bytes());
        body[7] = 229;
        body[8] = 30;
        body[9] = if cmd == 0 && q[2] == 0x14 { 0x14 } else { cmd };
        for (i, at) in [14, 21, 42].into_iter().take(fans).enumerate() {
            body[at - 4] = s.fans[i];
            body[at - 3] = if s.fans[i] == 2 { 255 } else { 0 };
            body[at] = if s.fans[i] == 2 { 255 } else { [26, 51, 76][i] };
            body[at + 1..at + 3].copy_from_slice(&[1499u16, 1512, 1777][i].to_le_bytes());
        }
        body[24] = s.pump;
        body[25] = [128, 170, 255][s.pump as usize];
        body[28] = body[25];
        body[29..31].copy_from_slice(&2702u16.to_le_bytes());
        seal(&mut r);
        r
    }
}

struct Handle {
    info: HidInfo,
    device: Arc<Fake>,
    closed: AtomicBool,
}

impl Handle {
    fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) || self.device.unplugged.load(Ordering::Acquire) {
            return Err(DeviceError::lost("Unplugged."));
        }
        if self.device.locked.load(Ordering::Acquire) {
            return Err(DeviceError::timeout("Locked."));
        }
        limit.check()
    }
}

impl HidConnection for Handle {
    fn info(&self) -> &HidInfo {
        &self.info
    }
    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        self.check(limit)?;
        assert_eq!(report.len(), 65);
        assert_eq!(report[0], 0);
        let q: &Packet = report[1..].try_into().unwrap();
        let mut reply = self.device.answer(&self.info, q);
        let filter = self.device.filter.lock().unwrap().clone();
        if let Some(filter) = filter {
            filter(&self.device, q, &mut reply);
        }
        if !reply.is_empty() && !self.closed.load(Ordering::Acquire) {
            self.device.queue(reply)
        }
        Ok(())
    }
    fn read(&self, buf: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        self.check(limit)?;
        let r = self.device.input.lock().unwrap().pop_front().ok_or_else(|| DeviceError::timeout("Silent."))?;
        buf[..r.len()].copy_from_slice(&r);
        Ok(r.len())
    }
    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.device.input.lock().unwrap().clear();
            self.device.open.store(false, Ordering::Release);
        }
    }
    fn discard_input(&self) -> DeviceResult<()> {
        panic!("never discard a sign of another program")
    }
    fn set_feature(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        panic!("forbidden feature")
    }
    fn get_feature(&self, _: &mut [u8], _: &Limit) -> DeviceResult<()> {
        panic!("forbidden feature")
    }
}
