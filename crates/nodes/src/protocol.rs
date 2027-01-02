// SPDX-License-Identifier: GPL-3.0-or-later
// liquidctl driver/commander_pro.py (_send_command), Marshall Asch and contributors, GPL-3.0-or-later.
// Linux drivers/hwmon/corsair-cpro.c (send_usb_cmd, ccp_get_errno), Marius Zachmann, GPL-2.0-or-later.
// OpenRGB Controllers/CorsairLightingNodeController/CorsairLightingNodeController.cpp (WriteAndRead),
// Adam Honse, and Controllers/CorsairController/CorsairDeviceGuard.cpp, GPL-2.0-or-later.
use nocue_core::{
    device::{DeviceError, DeviceResult, Fault},
    hid::{HidConnection, HidInfo},
    limit::Limit,
};
use nocue_hid::{Guard, SharedMutex};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const INPUT: usize = 17;
const OUTPUT: usize = 65;
pub(super) type Reply = [u8; INPUT - 2];

pub(super) fn usable(info: &HidInfo) -> bool {
    // Both sizes include Windows' leading report ID. Linux uses a 63-byte output
    // payload for Commander PRO, OpenRGB and liquidctl send 64. The last byte is padding.
    info.input_len == INPUT && (info.output_len == OUTPUT || (matches!(info.product_id, 0x0c10 | 0x1d00) && info.output_len == 64))
}

pub(super) struct Wire {
    hid: Box<dyn HidConnection>,
    mutex: Arc<SharedMutex>,
    closed: AtomicBool,
    pub withdrawn: Arc<AtomicBool>,
}

pub(super) struct Turn<'a> {
    wire: &'a Wire,
    _guard: Option<Guard<'a>>,
}

impl Wire {
    pub fn new(hid: Box<dyn HidConnection>, mutex: Arc<SharedMutex>) -> DeviceResult<Self> {
        if !usable(hid.info()) {
            hid.close();
            return Err(DeviceError::bad_reply("Unexpected controller report size."));
        }
        Ok(Self { hid, mutex, closed: AtomicBool::new(false), withdrawn: Arc::default() })
    }

    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.hid.close();
        }
    }

    pub fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) || self.withdrawn.load(Ordering::Acquire) {
            Err(DeviceError::lost("The controller is disconnected."))
        } else {
            limit.check()
        }
    }

    pub fn cooling(&self, limit: &Limit, rescue: bool) -> DeviceResult<Turn<'_>> {
        self.check(limit)?;
        // A neighbouring meter can hold the shared mutex through a 150 ms timeout.
        let wait = if rescue { Duration::from_millis(40).min(limit.remaining() / 5) } else { Duration::from_millis(300) };
        let guard = self.mutex.acquire(wait, limit, &self.closed)?;
        self.check(limit)?;
        // A stalled first handle can still own the Windows mutex. Only an emergency
        // handback through the other handle may proceed without it.
        if guard.is_none() && !rescue {
            return Err(DeviceError::timeout("The fan controller is busy. Close other monitoring programs and try again."));
        }
        Ok(Turn { wire: self, _guard: guard })
    }

    pub fn light(&self, command: &[u8], limit: &Limit) -> DeviceResult<bool> {
        self.check(limit)?;
        let Some(guard) = self.mutex.acquire(Duration::from_millis(40), limit, &self.closed)? else {
            self.check(limit)?;
            return Ok(false);
        };
        let turn = Turn { wire: self, _guard: Some(guard) };
        turn.ask(command, &limit.at_most(Duration::from_millis(40)))?;
        Ok(true)
    }
}

impl Turn<'_> {
    pub fn disconnect(&self) {
        self.wire.close();
    }

    pub fn ask(&self, command: &[u8], limit: &Limit) -> DeviceResult<Reply> {
        self.request(command, limit)?.ok_or_else(|| DeviceError::bad_reply("The controller cannot report this fan duty."))
    }

    /// Only status 12 on a 22 request means no duty, distinct from a missing or malformed answer.
    pub fn fixed_duty(&self, port: u8, limit: &Limit) -> DeviceResult<Option<u8>> {
        Ok(self.request(&[0x22, port], limit)?.map(|data| data[0]))
    }

    fn request(&self, command: &[u8], limit: &Limit) -> DeviceResult<Option<Reply>> {
        let result = self.exchange(command, &limit.at_most(Duration::from_millis(150)));
        if result.as_ref().is_err_and(DeviceError::is_lost) {
            self.wire.close();
        }
        result
    }

    fn exchange(&self, command: &[u8], limit: &Limit) -> DeviceResult<Option<Reply>> {
        let wire = self.wire;
        let mut request = [0; OUTPUT];
        let request =
            request.get_mut(..wire.hid.info().output_len).ok_or_else(|| DeviceError::bad_reply("Invalid controller report size."))?;
        let Some((&code, _)) = command.split_first() else { return Err(DeviceError::not_allowed("Missing controller command.")) };
        request
            .get_mut(1..)
            .and_then(|payload| payload.get_mut(..command.len()))
            .ok_or_else(|| DeviceError::not_allowed("The controller command is too long."))?
            .copy_from_slice(command);

        wire.check(limit)?;
        wire.hid.discard_input()?;
        wire.check(limit)?;
        wire.hid.write(request, limit)?;
        wire.check(limit)?;
        let mut report = [0; INPUT];
        let length = wire.hid.read(&mut report, limit)?;
        wire.check(limit)?;
        if length != INPUT || report[0] != 0 {
            return Err(DeviceError::bad_reply("The controller returned an invalid report."));
        }
        let no_duty = code == 0x22 && report[1] == 0x12;
        if report[1] != 0 && !no_duty {
            return Err(DeviceError::bad_reply(format!("The controller refused command {code:02X} with status {:02X}.", report[1])));
        }
        // No command, channel or sequence number is echoed. Check the payload shape against the
        // captures and refuse a second queued answer instead of confirming a handback with a stale one.
        let used = match code {
            0x02 => 3,
            0x10 => 4,
            0x11 | 0x12 | 0x21 => 2,
            0x20 => 6,
            0x22 if !no_duty => 1,
            _ => 0,
        };
        if report[2 + used..].iter().any(|&b| b != 0) {
            return Err(DeviceError::bad_reply("The controller answered a different question."));
        }
        // Streaming planes can discard a duplicate at the start of the next packet.
        // A handback is the last command on the port, so check it immediately.
        if used > 0 || no_duty || code == 0x23 || matches!(command, [0x38, _, 1]) {
            match wire.hid.read(&mut [0; INPUT], &limit.at_most(Duration::from_millis(1))) {
                Err(e) if e.fault == Fault::Timeout => (),
                Err(e) => return Err(e),
                Ok(_) => {
                    return Err(DeviceError::bad_reply("Conflicting controller replies. Close other monitoring programs and try again."));
                }
            }
            wire.check(limit)?;
        }
        let mut data = [0; INPUT - 2];
        data.copy_from_slice(&report[2..]);
        Ok((!no_duty).then_some(data))
    }
}
