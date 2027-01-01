// SPDX-License-Identifier: GPL-3.0-or-later
//! Bulk USB has one exclusive port and no HID reports. Check every accepted command before
//! damaging the simulated acknowledgement, even if another thread is closing the connection.
use super::{Bus, Kind, Lie, Script};
use nocue_core::{
    device::{DeviceError, DeviceResult},
    limit::Limit,
    usb::{UsbConnection, UsbInfo, UsbSystem},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering::Relaxed},
};

#[derive(Default)]
pub struct Usb {
    script: Option<Arc<Script>>,
    taken: Arc<AtomicBool>,
    permitted: AtomicBool,
}

impl Usb {
    pub fn new(bus: &Bus) -> Self {
        assert_eq!(bus.script.model.kind, Kind::Asetek);
        Self { script: Some(bus.script.clone()), ..Self::default() }
    }

    pub fn permit(&self) {
        self.permitted.store(true, Relaxed);
    }
}

impl UsbSystem for Usb {
    fn enumerate(&self) -> DeviceResult<Vec<UsbInfo>> {
        let Some(s) = &self.script else { return Ok(vec![]) };
        let product_id = s.model.pid;
        let place = format!("{product_id:04X}@{:016x}", s.seed);
        Ok(vec![UsbInfo { path: "badcafe".into(), product_id, place }])
    }

    fn open(&self, info: &UsbInfo, limit: &Limit) -> DeviceResult<Box<dyn UsbConnection>> {
        limit.check()?;
        assert!(self.permitted.load(Relaxed), "opened the port before cooling consent");
        assert!(self.enumerate()?.contains(info));
        let script = self.script.clone().unwrap();
        script.check()?;
        if self.taken.swap(true, Relaxed) {
            return Err(DeviceError::lost("Simulated exclusive port is busy."));
        }
        Ok(Box::new(Port { script, taken: self.taken.clone(), pump: AtomicU8::new(1), closed: AtomicBool::default() }))
    }
}

struct Port {
    script: Arc<Script>,
    taken: Arc<AtomicBool>,
    pump: AtomicU8,
    closed: AtomicBool,
}

impl Drop for Port {
    fn drop(&mut self) {
        self.taken.store(false, Relaxed);
    }
}

fn check_curve(bytes: &[u8], count: usize) {
    assert_eq!(bytes.len(), count * 2);
    let (degrees, duties) = bytes.split_at(count);
    let mut previous = None;
    for (&t, &d) in degrees.iter().zip(duties) {
        assert!(t <= 60 && d <= 100);
        if let Some((temp, duty)) = previous {
            assert!(d >= duty);
            assert!(t > temp || (temp, duty, t, d) == (60, 100, 60, 100));
        }
        previous = Some((t, d));
    }
    assert_eq!(duties.last(), Some(&100));
}

impl Port {
    fn answer(&self, request: &[u8], reply: &mut [u8]) -> usize {
        let pid = self.script.model.pid;
        match pid {
            0x0c02 | 0x0c03 | 0x0c07..=0x0c0a => {
                match request {
                    [0x20, padding @ ..] => {
                        assert_eq!(padding.len(), if pid < 0x0c08 { 31 } else { 0 });
                        assert!(padding.iter().all(|&b| b == 0));
                    }
                    [0x11, 0, data @ ..] => check_curve(data, 6),
                    [0x13, 0x32..=0x42] => {}
                    _ => panic!("unsafe 690LC command {request:x?}"),
                }
                reply[..2].copy_from_slice(&1200u16.to_be_bytes());
                reply[8..10].copy_from_slice(&2200u16.to_be_bytes());
                reply[10] = 34;
                reply[14] = 5;
                reply[23..27].copy_from_slice(&[1, 2, 3, 4]);
                32
            }
            0x0c12 | 0x0c13 | 0x0c15 => {
                let fans = if pid == 0x0c12 { 3 } else { 2 };
                let data: &[u8] = match request {
                    [0xaa] => &[1, 2, 3, 4],
                    [0xa9] => &[34, 5, 0],
                    [0x41, fan] if *fan < fans => &[*fan, 4, 176],
                    [0x31] => &[8, 152],
                    [0x33] => &[self.pump.load(Relaxed)],
                    [0x32, mode @ 0..=2] => {
                        self.pump.store(*mode, Relaxed);
                        &[]
                    }
                    [0x40, fan, data @ ..] if *fan < fans => {
                        check_curve(data, 7);
                        &[]
                    }
                    _ => panic!("unsafe Hydro PRO command {request:x?}"),
                };
                reply[..3].copy_from_slice(&[request[0], 0x12, 0x34]);
                reply[3..3 + data.len()].copy_from_slice(data);
                3 + data.len()
            }
            _ => panic!("unknown bulk cooler {pid:04X}"),
        }
    }
}

impl UsbConnection for Port {
    fn exchange(&self, request: &[u8], reply: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        let script = &self.script;
        script.check()?;
        limit.check()?;
        if self.closed.load(Relaxed) {
            return Err(DeviceError::lost("Closed simulated bulk port."));
        }
        reply.fill(0);
        let n = self.answer(request, reply);
        let bytes = &mut reply[..n];
        if script.payloads {
            return Ok(script.payload(bytes));
        }
        let fault = script.next(limit)?;
        if matches!(fault, Some((Lie::Missing, _))) {
            return Err(DeviceError::timeout("Missing bulk reply."));
        }
        if script.flood.try_update(Relaxed, Relaxed, |n| n.checked_sub(1)).is_ok() {
            bytes.fill(0xf7);
            return Ok(n);
        }
        Ok(script.corrupt(bytes, fault))
    }

    fn close(&self) {
        self.closed.store(true, Relaxed);
    }
}
