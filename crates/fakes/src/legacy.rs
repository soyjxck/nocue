// SPDX-License-Identifier: GPL-3.0-or-later
// liquidctl liquidctl/driver/{hydro_platinum,commander_pro}.py _send_command (GPL-3.0-or-later).
// Small test firmwares for the other two protocols in the test plan. No driver code calls these.
use crate::Firmware;
use std::time::Duration;

fn crc(bytes: &[u8]) -> u8 {
    let mut out = 0u8;
    for b in bytes {
        out ^= b;
        for _ in 0..8 {
            out = if out & 0x80 != 0 { (out << 1) ^ 7 } else { out << 1 };
        }
    }
    out
}

/// The caller can supply a recorded payload (without Windows report id). Echo and checksum are filled on each reply.
pub struct Platinum {
    pub payload: [u8; 64],
    last: Option<(u8, Duration)>,
    pub locked: bool,
}
impl Default for Platinum {
    fn default() -> Self {
        Self { payload: [0; 64], last: None, locked: false }
    }
}
impl Firmware for Platinum {
    fn report(&mut self, q: &[u8], now: Duration) -> Vec<Vec<u8>> {
        let sequence = q.get(2).copied().unwrap_or(0) >> 3;
        if self.locked
            || q.len() != 65
            || q[..2] != [0, 0x3f]
            || sequence == 0
            || crc(&q[2..]) != 0
            || self
                .last
                .is_some_and(|(previous, when)| sequence != previous % 31 + 1 || now.saturating_sub(when) < Duration::from_millis(5))
        {
            self.locked = true;
            return vec![];
        }
        self.last = Some((sequence, now));
        self.payload[0] = 0x3f;
        self.payload[1] = q[2];
        self.payload[63] = crc(&self.payload[1..63]);
        vec![[&[0], &self.payload[..]].concat()]
    }
}

/// Two light outputs, one fitted probe, one three-pin fan. No command echo.
#[derive(Default)]
pub struct LightingNode {
    pub software: [bool; 2],
    pub duty: u8,
    last: Duration,
}
impl Firmware for LightingNode {
    fn tick(&mut self, now: Duration) -> Vec<Vec<u8>> {
        if now.saturating_sub(self.last) >= Duration::from_secs(20) {
            self.software = [false; 2];
        }
        vec![]
    }
    fn report(&mut self, q: &[u8], now: Duration) -> Vec<Vec<u8>> {
        assert_eq!(q.len(), 65);
        assert_eq!(q[0], 0);
        self.last = now;
        let mut r = vec![0; 17];
        match q[1] {
            2 => r[2..5].copy_from_slice(&[1, 2, 3]),
            0x10 | 0x20 => r[2] = 1,
            0x11 if q[2] == 0 => r[2..4].copy_from_slice(&2500u16.to_be_bytes()),
            0x11 => r[1] = 0x11,
            0x21 if q[2] == 0 => r[2..4].copy_from_slice(&1200u16.to_be_bytes()),
            0x22 if q[2] == 0 => r[1] = 0x12,
            0x23 if q[2] == 0 && q[3] <= 100 => self.duty = q[3],
            0x32 => {
                assert!(q[2] < 2 && q[4] <= 50 && q[5] < 3);
            }
            0x33 => assert_eq!(q[2], 0xff),
            0x34 | 0x37 => assert!(q[2] < 2),
            0x38 => {
                assert!(matches!(q[3], 1 | 2));
                self.software[usize::from(q[2])] = q[3] == 2;
            }
            0x35 => panic!("unexpected stored effect"),
            _ => r[1] = 1,
        }
        vec![r]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sequence_wrap_and_status_checksum() {
        let mut dev = Platinum::default();
        for i in 0..64 {
            let mut q = [0; 65];
            q[1] = 0x3f;
            q[2] = ((i % 31 + 1) as u8) << 3;
            q[3] = 0xff;
            q[64] = crc(&q[2..64]);
            let r = dev.report(&q, Duration::from_millis(i * 5));
            assert_eq!(crc(&r[0][2..]), 0);
            assert_eq!(r[0][2], q[2]);
            assert!(!dev.locked);
        }
    }
    #[test]
    fn missing_probe_three_pin_and_effect_timeout() {
        let mut dev = LightingNode::default();
        let mut send = |cmd, port, mode| {
            let mut q = [0; 65];
            q[1..4].copy_from_slice(&[cmd, port, mode]);
            dev.report(&q, Duration::ZERO)[0][1]
        };
        assert_eq!(send(0x11, 1, 0), 0x11);
        assert_eq!(send(0x22, 0, 0), 0x12);
        assert_eq!(send(0x38, 0, 2), 0);
        assert!(dev.software[0]);
        dev.tick(Duration::from_secs(20));
        assert!(!dev.software[0]);
    }
}
