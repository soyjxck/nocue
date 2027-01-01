// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use super::{
    bragi,
    models::{Kind, Model},
};
use nocue_core::device::DeviceResult;
use nocue_fakes::{Bragi, Firmware};

pub struct Sim {
    model: Model,
    files: Option<Bragi>,
    pumps: Arc<AtomicU64>,
    duties: [u8; 6],
    pump: u8,
    counter: u16,
    page: usize,
}

impl Sim {
    pub fn new(model: Model, len: usize, pumps: Arc<AtomicU64>) -> Self {
        Self {
            model,
            files: model.format().map(|fmt| bragi::prepare(model, fmt, len)),
            pumps,
            duties: [80; 6],
            pump: 2,
            counter: 0,
            page: 0,
        }
    }

    fn nodes(&mut self, q: &[u8]) -> Vec<u8> {
        let mut r = vec![0; 17];
        let port = usize::from(q[1]);
        match q[0] {
            2 => r[2..5].copy_from_slice(&[0, 9, 212]),
            0x10 => r[2..6].copy_from_slice(&[1, 1, 0, 1]),
            0x11 => r[2..4].copy_from_slice(&2691i16.to_be_bytes()),
            0x12 => r[2..4].copy_from_slice(&[12066u16, 4965, 3359][port].to_be_bytes()),
            0x20 => r[2..8].copy_from_slice(&[1, 1, 2, 0, 0, 0]),
            0x21 => r[2..4].copy_from_slice(&940u16.to_be_bytes()),
            0x22 if port == 2 => r[2] = self.duties[port],
            0x22 => r[1] = 0x12,
            0x23 => {
                assert!(port < 6 && q[2] <= 100);
                if self.pumps.load(Ordering::Relaxed) & (1 << port) != 0 {
                    assert!(q[2] >= 50);
                }
                self.duties[port] = q[2];
            }
            0x32 => assert!(port < 2 && (1..=50).contains(&q[3]) && q[4] < 3 && u16::from(q[2]) + u16::from(q[3]) <= 204),
            0x33 => assert_eq!(port, 255),
            0x38 => assert!(port < 2 && matches!(q[2], 1 | 2)),
            _ => panic!("forbidden node command {:x}", q[0]),
        }
        r
    }

    fn psu(&mut self, q: &[u8]) -> Vec<u8> {
        assert!(q[3..].iter().all(|&v| v == 0));
        let mut r = vec![0; 65];
        r[1..3].copy_from_slice(&q[..2]);
        let sample = match q[..3] {
            [0xfe, 3, 0] => {
                r[3..10].copy_from_slice(b"RM1000i");
                return r;
            }
            [2, 0, p @ 0..=2] => {
                self.page = p.into();
                return r;
            }
            [3, reg, 0] => match reg {
                0xf0 => 1,
                0x3b => 40,
                0xd8 => 2,
                0x88 => 0xf9ccu16,
                0x89 => 0xf02b,
                0x8d => 0xf086,
                0x8e => 0xf06a,
                0x90 => 0x03c8,
                0xee => 0x0846,
                0x8b => [0xd2ff, 0xd141, 0xd0d3][self.page],
                0x8c => 0xf02b,
                0x96 => 0x083e,
                _ => panic!("unexpected PSU register {reg:x}"),
            },
            _ => panic!("forbidden PSU command {:x?}", &q[..3]),
        };
        r[3..5].copy_from_slice(&sample.to_le_bytes());
        r
    }

    fn hydro(&mut self, q: &[u8]) -> Vec<u8> {
        assert_eq!(q[0], 0x3f);
        let cmd = q[1] & 7;
        match (cmd, q[2]) {
            (0, 0xff) => assert!(q[3..63].iter().all(|&b| b == 0)),
            (0 | 3, 0x14) => {
                if cmd == 0 {
                    assert!(q[23] <= 2, "only the three safe pump presets");
                    self.pump = q[23];
                } else {
                    assert_eq!(q[23], 255);
                }
                for offset in [11, 17] {
                    assert!(q[offset] == 0 || (q[offset] == 2 && q[offset + 5] == 255));
                }
            }
            (1..=6, _) => {}
            _ => panic!("forbidden Hydro command {cmd:x}"),
        }
        self.counter = self.counter.wrapping_add(1);
        let mut out = vec![0; 65];
        let r = &mut out[1..];
        r[..4].copy_from_slice(&[255, q[1], 0x11, 15]);
        r[5..7].copy_from_slice(&self.counter.to_le_bytes());
        r[7..10].copy_from_slice(&[229, 30, if cmd == 0 && q[2] == 0x14 { 0x14 } else { cmd }]);
        for at in [14, 21, 42] {
            r[at] = 51;
            r[at + 1..at + 3].copy_from_slice(&1499u16.to_le_bytes());
        }
        r[24] = self.pump;
        r[25] = [128, 170, 255][self.pump as usize];
        r[28] = r[25];
        r[29..31].copy_from_slice(&2702u16.to_le_bytes());
        seal(&mut out);
        out
    }
}

pub fn seal(report: &mut [u8]) {
    let mut crc = 0u8;
    for &b in &report[2..64] {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 128 != 0 { (crc << 1) ^ 7 } else { crc << 1 };
        }
    }
    report[64] = crc;
}

impl Firmware for Sim {
    fn report(&mut self, b: &[u8], now: Duration) -> Vec<Vec<u8>> {
        let model = self.model;
        if let Some(f) = &mut self.files {
            bragi::check(f, model, b, self.pumps.load(Ordering::Relaxed));
            return f.report(b, now);
        }
        let q = &b[1..];
        match model.kind {
            Kind::Hydro => vec![self.hydro(q)],
            Kind::Node | Kind::Pro => vec![self.nodes(q)],
            Kind::Psu => vec![self.psu(q)],
            Kind::Peripheral if model.sabre_v2() => {
                let check = |bytes: &[u8]| bytes.iter().fold(0x55u8, |sum, &byte| sum.wrapping_sub(byte));
                assert_eq!(b.len(), 17);
                assert_eq!(check(b), 0);
                assert!(b[6..16].iter().all(|&byte| byte == 0));
                let mut response = b.to_vec();
                match b[..6] {
                    [8, 3, 0, 0, 0, 0] if matches!(model.pid, 0x2b2a | 0x2b34 | 0x2b35) => {
                        response[5..7].copy_from_slice(&[4, 1]);
                    }
                    [8, 4, 0, 0, 0, 0] => response[5..10].copy_from_slice(&[4, 75, 0, 0x0f, 0xa0]),
                    // Invalid field checksums must disable settings without disabling battery readings.
                    [8, 8, 0, 0, 0 | 2 | 4 | 10 | 0xab | 0xad | 0xaf | 0xb1, 2] | [8, 8, 0, 0, 12 | 16 | 20 | 24 | 28, 4] => {}
                    _ => panic!("unexpected SABRE command {b:x?}"),
                }
                response[16] = check(&response[..16]);
                vec![response]
            }
            Kind::Headset => match b {
                [0xc9, 0x64, ..] => vec![vec![0x64, 0, 63, if model.receiver { 177 } else { 16 }, 5]],
                [0xc9, 0x65, ..] => vec![vec![0x65, 0, 0, 0, 0]],
                [0xc9, 0x66, ..] => vec![vec![0x66, 3, 1, 2, 4]],
                [0xcb, 1, 5, 0xff | 0x30, ..]
                | [0xcb, 3, 0x1c, _, 0x16, _, 0x17, _, ..]
                | [0xcb, 6, 0x1c, _, 0x1d, _, 0x16, _, 0x18, _, 0x17, _, 0x19, _, ..] => vec![],
                _ => panic!("forbidden classic command {:x?}", &b[..4]),
            },
            Kind::Legacy if model.legacy_battery_report() => {
                // Battery-only devices must never see a mode change, a pairing
                // request, a lighting packet or the SE receiver's link query.
                let mut request = [0u8; 65];
                request[..3].copy_from_slice(&[0, 0x0e, 0x50]);
                assert_eq!(b, request);
                let mut answer = request.to_vec();
                answer[5..7].copy_from_slice(&[3, 1]);
                vec![answer]
            }
            Kind::Legacy => match q {
                [0x0e, 1, ..] => {
                    let mut r = vec![0; 65];
                    r[1..3].copy_from_slice(&q[..2]);
                    r[9..11].copy_from_slice(&[23, 1]);
                    r[13..15].copy_from_slice(&[0x1c, 0x1b]);
                    r[15..17].copy_from_slice(&model.pid.to_le_bytes());
                    r[17] = 1;
                    r[21] = model.legacy_class();
                    vec![r]
                }
                [7, 4, 1 | 2, ..]
                | [7, 5, 2, 0, 1 | 3 | 4, ..]
                | [7, 0x22 | 0x25 | 0x28 | 0x27 | 0x0a | 0x13 | 0x30 | 0x40 | 0x48 | 0xa6 | 0xaa, ..]
                | [0x7f, 1..=4, 24 | 36 | 48 | 60, 0, ..] => vec![],
                _ => panic!("forbidden legacy command {:x?}", &q[..4]),
            },
            Kind::Lcd => {
                assert!(
                    matches!(b,[2,5,_,_,_,0,lo,hi,..] if u16::from_le_bytes([*lo,*hi])<=1016)
                        || (model.pid == 0x0c42 && b.starts_with(&[2, 7, 31]))
                );
                vec![]
            }
            _ => unreachable!(),
        }
    }

    fn get_feature(&mut self, r: &mut [u8], _: Duration) -> DeviceResult<()> {
        if self.model.kind == Kind::Legacy {
            r[1] = 0x0e;
            r[2] = self.page as u8;
            r[5] = if self.page == 0x51 { 2 } else { 3 };
            return Ok(());
        }
        assert_eq!(self.model.kind, Kind::Lcd);
        match r[0] {
            5 => r[6..14].copy_from_slice(b"0.1.0.21"),
            0x18 if self.model.pid == 0x0c42 => r[2..4].copy_from_slice(&316i16.to_le_bytes()),
            _ => panic!("unknown feature {:x}", r[0]),
        }
        Ok(())
    }
    fn set_feature(&mut self, q: &[u8], _: Duration) -> DeviceResult<()> {
        if self.model.kind == Kind::Legacy {
            assert!(matches!(self.model.pid, 0x1b4b | 0x1b51));
            assert!(matches!(q, [0, 0x0e, 0x50 | 0x51, ..]) && q[3..].iter().all(|&v| v == 0));
            self.page = q[2].into();
            return Ok(());
        }
        assert_eq!(self.model.kind, Kind::Lcd);
        assert!(matches!(q, [3, 0x0b | 0x0c | 0x1d | 0x1e, _, 1, ..]) && q[4..].iter().all(|&v| v == 0));
        Ok(())
    }
}
