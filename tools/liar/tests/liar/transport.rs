// SPDX-License-Identifier: GPL-3.0-or-later
//! Faults are applied at the HID boundary. The fake firmware only sees what
//! the driver actually sent, including writes whose acknowledgement is lost.
pub mod asetek;

use super::{
    firmware::{Sim, seal},
    models::{Kind, Model},
};
use nocue_core::{
    device::{DeviceError, DeviceResult},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
};
use nocue_fakes::{Format, Plug, World};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    thread,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Clean,
    Open,
    Running,
    Payload,
}

#[derive(Clone, Copy)]
pub struct Random(pub u64);
impl Random {
    pub fn next(&mut self) -> u64 {
        // SplitMix64. The sequence is stable across standard library releases.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let x = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let y = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        y ^ (y >> 31)
    }
    pub fn index(&mut self, n: usize) -> usize {
        self.next() as usize % n
    }
    pub fn fill(&mut self, b: &mut [u8]) {
        for v in b {
            *v = self.next() as u8;
        }
    }
}

fn serial(seed: u64, stage: Stage) -> Option<String> {
    if stage == Stage::Clean {
        return Some(format!("SN{seed:016x}"));
    }
    let mut rng = Random(seed);
    Some(match rng.index(9) {
        0 => return None,
        1 => String::new(),
        2 => "SN/other".into(),
        3 => "SN\\other".into(),
        4 => "SN\u{1b}\n\u{7f}x".into(),
        5 => "SN\u{85}X".into(),
        // Windows' unpaired UTF-16 surrogates reach Rust via lossy decoding.
        6 => String::from_utf16_lossy(&[0xd800, 65, 0xdfff]),
        7 => "界".repeat(126),
        _ => String::from_utf16_lossy(&(0..126).map(|_| rng.next() as u16).collect::<Vec<_>>()),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lie {
    Noise,
    Zero,
    Max,
    Boundary,
    Text,
    Flip,
    Several,
    Wrong,
    Short,
    Long,
    Late,
    Missing,
    Flood,
    Lost,
}
const LIES: [Lie; 14] = [
    Lie::Noise,
    Lie::Zero,
    Lie::Max,
    Lie::Boundary,
    Lie::Text,
    Lie::Flip,
    Lie::Several,
    Lie::Wrong,
    Lie::Short,
    Lie::Long,
    Lie::Late,
    Lie::Missing,
    Lie::Flood,
    Lie::Lost,
];
pub const ALL: usize = (1 << LIES.len()) - 1;
pub static COVERED: AtomicUsize = AtomicUsize::new(0);
pub static UNSOLICITED: AtomicUsize = AtomicUsize::new(0);

struct Script {
    model: Model,
    seed: u64,
    enabled: AtomicBool,
    payloads: bool,
    lost: AtomicBool,
    count: AtomicUsize,
    flood: AtomicUsize,
    events: AtomicUsize,
    first: usize,
}

impl Script {
    fn check(&self) -> DeviceResult<()> {
        if self.lost.load(Relaxed) {
            return Err(DeviceError::lost("Simulated disconnect."));
        }
        Ok(())
    }
    fn next(&self, limit: &Limit) -> DeviceResult<Option<(Lie, Random)>> {
        self.check()?;
        limit.check()?;
        if !self.enabled.load(Relaxed) {
            return Ok(None);
        }
        let i = self.count.fetch_add(1, Relaxed);
        if i < self.first {
            return Ok(None);
        }
        let mut rng = Random(self.seed.wrapping_add(i as u64));
        let index = if i == self.first {
            self.seed as usize % LIES.len()
        } else {
            if !rng.next().is_multiple_of(3) {
                return Ok(None);
            }
            rng.index(LIES.len())
        };
        let lie = LIES[index];
        COVERED.fetch_or(1 << index, Relaxed);
        match lie {
            Lie::Missing => Ok(Some((lie, rng))),
            Lie::Late => {
                // Leave the answer queued for a subsequent request.
                thread::sleep(limit.remaining().min(Duration::from_millis(3)));
                Err(DeviceError::timeout("Simulated late response."))
            }
            Lie::Lost => {
                self.lost.store(true, Relaxed);
                self.check()?;
                unreachable!()
            }
            Lie::Flood => {
                self.flood.store(2048, Relaxed);
                Ok(None)
            }
            _ => Ok(Some((lie, rng))),
        }
    }

    // Preserve the envelope, checksums and discovery handshake. This stream
    // reaches parsers that indiscriminate corruption would almost never reach.
    fn payload(&self, b: &mut [u8]) -> usize {
        if b.len() < 5 && self.model.consumer_report().is_none() {
            return b.len();
        }
        let mut rng = Random(self.seed.wrapping_add(self.count.fetch_add(1, Relaxed) as u64));
        match self.model.kind {
            Kind::Link => {
                if !b.starts_with(&[0, 4, 1, 8, 0]) {
                    return b.len();
                }
                // The addressed pump's model file has a TLV name and a LED array.
                let mut name = b"ZLIE".to_vec();
                match rng.index(6) {
                    0 => name.extend(b"/part"),
                    1 => name.extend(b"\n\x1b"),
                    2 => name.extend([0xed, 0xa0, 0x80]),
                    3 => name.resize(126, b'X'),
                    4 => name.extend([0, 0xff, 0xfe]),
                    _ => name.extend(b" pump"),
                }
                let n = name.len();
                let data = &mut b[5..];
                data[4..8].copy_from_slice(&[(n + 24) as u8, 0, 3, n as u8]);
                data[8..8 + n].copy_from_slice(&name);
                data[8 + n..10 + n].copy_from_slice(&[12, 20]);
                data[10 + n..30 + n].fill(3);
                return b.len();
            }
            Kind::Core if b[2] != 8 => return b.len(),
            Kind::Headset | Kind::Peripheral if self.model.format().is_some() && b.iter().skip(5).all(|&v| v == 0) => return b.len(),
            _ => {}
        }
        let pick = [Lie::Boundary, Lie::Flip, Lie::Several, Lie::Text, Lie::Max, Lie::Zero];
        let fault = pick[rng.index(pick.len())];
        self.corrupt(b, Some((fault, rng)))
    }

    fn corrupt(&self, b: &mut [u8], fault: Option<(Lie, Random)>) -> usize {
        let Some((lie, mut rng)) = fault else { return b.len() };
        if b.len() < 3 {
            return b.len();
        }
        let header = match self.model.format() {
            Some(Format::Link) => 5,
            Some(Format::Session) => 6,
            Some(_) => 4,
            None if self.model.consumer_report().is_some() => 1,
            None if self.model.kind == Kind::Hydro => 3,
            None if self.model.kind == Kind::Scuf => 4,
            None if self.model.kind == Kind::Asetek && self.model.pid >= 0x0c12 => 3,
            None if self.model.kind == Kind::Lcd => 6,
            None => 2,
        }
        .min(b.len() - 1);
        let data = &mut b[header..];
        match lie {
            Lie::Noise => rng.fill(b),
            Lie::Zero => data.fill(0),
            Lie::Max => data.fill(255),
            Lie::Boundary => {
                let edge = [0, 1, 2, 0x7f, 0x80, 0xfe, 255];
                let at = rng.index(data.len().min(17));
                data[at..].iter_mut().take(4).for_each(|v| *v = edge[rng.index(edge.len())]);
            }
            Lie::Text => {
                let s = if rng.next() & 1 == 0 { b"ZLIE/\n\xff\xfe".as_slice() } else { b"ZLIEtext" };
                for (d, c) in data.iter_mut().zip(s) {
                    *d = *c;
                }
            }
            Lie::Flip | Lie::Several => {
                let changes = if lie == Lie::Flip { 1 } else { 2 + rng.index(3) };
                for _ in 0..changes {
                    let at = rng.index(data.len().min(64));
                    data[at] ^= 1 << rng.index(8);
                }
            }
            Lie::Wrong => {
                for (byte, mask) in b[..header].iter_mut().rev().zip([0x55, 0x33]) {
                    *byte ^= mask;
                }
            }
            Lie::Short => {
                let n = rng.index(b.len());
                b[n..].fill(0);
                return n;
            }
            // The fake never writes past a slice. A bogus count must not make
            // a parser index beyond it, even when the count wraps on addition.
            Lie::Long => return if rng.next() & 1 == 0 { usize::MAX } else { b.len() + 1 },
            _ => unreachable!(),
        }
        if self.model.kind == Kind::Hydro && b.len() == 65 && lie != Lie::Noise {
            seal(b);
        }
        b.len()
    }
}

pub struct Bus {
    world: World,
    script: Arc<Script>,
    pub media: Option<Plug<Sim>>,
    pub pumps: Arc<AtomicU64>,
}

impl Bus {
    pub fn new(model: Model, seed: u64, stage: Stage) -> Arc<Self> {
        let world = World::new();
        let pumps = Arc::new(AtomicU64::new(u64::MAX));
        let mut media = None;
        for info in model.collections(serial(seed, stage), seed) {
            let firmware = Sim::new(model, info.input_len, pumps.clone());
            let plug = world.plug(info, firmware);
            if model.consumer_report().is_some() {
                media = Some(plug);
            }
        }
        let script = Arc::new(Script {
            model,
            seed,
            enabled: AtomicBool::new(stage == Stage::Open),
            payloads: stage == Stage::Payload,
            lost: AtomicBool::default(),
            count: AtomicUsize::default(),
            flood: AtomicUsize::default(),
            events: AtomicUsize::new(1),
            first: if stage == Stage::Open { Random(seed).index(5) } else { 0 },
        });
        Arc::new(Self { world, script, media, pumps })
    }
    pub fn key_events(&self) {
        self.script.events.store(12, Relaxed);
    }
    pub fn enable(&self) {
        self.script.enabled.store(true, Relaxed);
    }
}

impl HidSystem for Bus {
    fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
        self.world.enumerate(vendor)
    }
    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        self.script.check()?;
        Ok(Box::new(Connection {
            inner: self.world.open(info)?,
            script: self.script.clone(),
            closed: AtomicBool::default(),
            previous: Mutex::default(),
        }))
    }
}

struct Connection {
    inner: Box<dyn HidConnection>,
    script: Arc<Script>,
    closed: AtomicBool,
    previous: Mutex<Option<Vec<u8>>>,
}

impl Connection {
    fn output_ack(&self, limit: &Limit) -> DeviceResult<()> {
        if matches!(self.script.next(limit)?, Some((Lie::Missing, _))) {
            return Err(DeviceError::timeout("Missing completion."));
        }
        Ok(())
    }
}

impl HidConnection for Connection {
    fn info(&self) -> &HidInfo {
        self.inner.info()
    }
    fn usb_version(&self) -> Option<u16> {
        self.script.model.consumer_report().map(|_| 0x0123)
    }
    fn consumer_usages(&self, report: &[u8]) -> Option<Vec<u16>> {
        let id = self.script.model.consumer_report()?;
        assert_eq!(report.len(), self.info().input_len, "driver tried to decode a partial consumer report");
        if self.closed.load(Relaxed) || self.script.lost.load(Relaxed) {
            return None;
        }
        // Synthetic descriptor. 0x39 has a different bit order from the HS35.
        // An unsupported usage is distinct from both a parser failure and a release.
        let &[actual, bits, flags] = report else { return None };
        if id == 6 {
            assert_eq!(actual, id, "HS35 must ignore other report IDs before decoding");
        }
        if actual != id {
            return None;
        }
        match flags {
            0 => {
                let mut usages = [0xe9, 0xea, 0xe2, 0xcd, 0xb5, 0xb6, 0xb1, 0xb7];
                if id != 6 {
                    usages.reverse();
                }
                Some(usages.into_iter().enumerate().filter_map(|(i, usage)| (bits & (1 << i) != 0).then_some(usage)).collect())
            }
            1 => Some(vec![0x1e9]),
            _ => None,
        }
    }
    fn write(&self, b: &[u8], limit: &Limit) -> DeviceResult<()> {
        assert!(self.script.model.consumer_report().is_none(), "write to a passive headset");
        self.script.check()?;
        self.inner.write(b, limit)?;
        if self.script.model.kind == Kind::Lcd || (self.script.model.kind == Kind::Legacy && b[1] != 0x0e) {
            self.output_ack(limit)?;
        }
        Ok(())
    }
    fn read(&self, b: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        if self.closed.load(Relaxed) {
            return Err(DeviceError::lost("Closed test handle."));
        }
        let s = &self.script;
        s.check()?;
        limit.check()?;
        let fault = if s.flood.load(Relaxed) == 0 { s.next(limit)? } else { None };
        if matches!(fault, Some((Lie::Missing, _))) {
            self.inner.discard_input()?;
            return Err(DeviceError::timeout("No simulated reply."));
        }
        if s.flood.try_update(Relaxed, Relaxed, |v| v.checked_sub(1)).is_ok() {
            UNSOLICITED.fetch_add(1, Relaxed);
            b.fill(0xf7);
            return Ok(b.len());
        }
        if self.info().output_len == 0 && s.model.consumer_report().is_none() {
            let b = &mut b[..self.info().input_len];
            let Ok(i) = s.events.try_update(Relaxed, Relaxed, |v| v.checked_sub(1)) else {
                return Err(DeviceError::timeout("No key report."));
            };
            b.fill(0);
            let data = if s.model.kind == Kind::Legacy {
                b[0] = 3;
                1
            } else {
                let from = u8::from(s.model.dongle());
                if s.model.format() == Some(Format::Session) {
                    b[..5].copy_from_slice(&[0, from, 1, 2, 2]);
                    5
                } else {
                    b[..3].copy_from_slice(&[0, from, 2]);
                    3
                }
            };
            if i.is_multiple_of(2) {
                let n = (b.len() - data).min(20);
                // Pair each press with an empty release report.
                Random(s.seed ^ i as u64).fill(&mut b[data..data + n]);
            }
            return Ok(s.corrupt(b, fault));
        }
        let mut last = self.previous.lock().unwrap();
        let n = self.inner.read(b, limit)?;
        if s.payloads {
            return Ok(s.payload(&mut b[..n]));
        }
        if matches!(fault, Some((Lie::Wrong, _)))
            && let Some(previous) = last.take()
            && previous != b[..n]
        {
            b[..previous.len()].copy_from_slice(&previous);
            return Ok(previous.len());
        }
        *last = Some(b[..n].to_vec());
        Ok(s.corrupt(&mut b[..n], fault))
    }
    fn set_feature(&self, b: &[u8], limit: &Limit) -> DeviceResult<()> {
        assert!(self.script.model.consumer_report().is_none(), "feature write to a passive headset");
        self.script.check()?;
        self.inner.set_feature(b, limit)?;
        self.output_ack(limit)?;
        Ok(())
    }
    fn get_feature(&self, b: &mut [u8], limit: &Limit) -> DeviceResult<()> {
        assert!(self.script.model.consumer_report().is_none(), "feature request to a passive headset");
        self.inner.get_feature(b, limit)?;
        let count = if self.script.payloads {
            self.script.payload(b)
        } else {
            let fault = self.script.next(limit)?;
            if matches!(fault, Some((Lie::Missing, _))) {
                return Err(DeviceError::timeout("Missing feature."));
            }
            self.script.corrupt(b, fault)
        };
        if count > b.len() {
            return Err(DeviceError::bad_reply("Bad feature length."));
        }
        Ok(())
    }
    fn discard_input(&self) -> DeviceResult<()> {
        self.script.check()?;
        self.inner.discard_input()
    }
    fn close(&self) {
        self.closed.store(true, Relaxed);
        self.inner.close();
    }
}
