// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/scufenvisionpro{W,WU,V2W,V2WU}/*.go, transfer, setupAnalogDevices,
// setVibrationModuleValues, writeAnalogData, writeKeyAssignmentData, initLeds and writeColor.
// File read sequence from src/devices/slipstream/slipstream.go, read, and the checked Bragi
// size/read sequence used by noCUE's actuation driver. Nikola Jurkovic, GPL-3.0-or-later.
//! The SCUF drivers only demonstrate writes. Require the corresponding Bragi GET or size
//! and read to work twice in onboard mode. Never request software mode or the trigger backend.
//! The three upload endpoints and property numbers are private to the verified SCUF collection.
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use nocue_bragi::Wrapping;
use nocue_core::{
    device::{DeviceError, DeviceResult, Fault},
    hid::{HidConnection, HidInfo},
    limit::Limit,
};

pub(super) struct Link {
    hid: Box<dyn HidConnection>,
    pub(super) child: Option<u16>,
    closed: AtomicBool,
}

pub(super) fn unconfirmed() -> DeviceError {
    DeviceError::bad_reply("The controller did not confirm its settings. Check the connection and try again.")
}

pub(super) fn optional<T>(value: DeviceResult<T>, limit: &Limit) -> DeviceResult<Option<T>> {
    limit.check()?;
    match value {
        Ok(data) => Ok(Some(data)),
        Err(e) if matches!(e.fault, Fault::BadReply | Fault::Timeout) => Ok(None),
        Err(e) => Err(e),
    }
}

// A file id, handle and exact payload size. No stored profile endpoints.
pub(super) struct File<const N: usize>(u8, u8);
pub(super) const CURVES: File<59> = File(0x2b, 1);
pub(super) const BUTTONS: File<32> = File(2, 1);
pub(super) const LIGHTS: File<27> = File(1, 0);

// Some Bragi file-info responses have two metadata bytes before the size.
// Always require the exact known record length, never allocate from the response.
fn exact_size<const N: usize>(reply: &[u8; 60]) -> bool {
    let expected = (N as u32).to_le_bytes();
    reply.starts_with(&expected) || reply[2..].starts_with(&expected)
}

impl Link {
    pub(super) fn new(hid: Box<dyn HidConnection>, child: Option<u16>) -> Self {
        Self { hid, child, closed: AtomicBool::new(false) }
    }

    pub(super) fn info(&self) -> &HidInfo {
        self.hid.info()
    }

    pub(super) fn target(&self) -> u8 {
        u8::from(self.child.is_some())
    }

    pub(super) fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.hid.close();
        }
    }

    pub(super) fn is_open(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
    }

    pub(super) fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if !self.is_open() {
            return Err(DeviceError::lost("The SCUF controller is disconnected."));
        }
        limit.check()
    }

    // The meter lock covers a whole change including every readback. The independent
    // button handle never writes. Never resend an uncertain SET.
    fn exchange(&self, command: &[u8], limit: &Limit) -> DeviceResult<[u8; 60]> {
        self.transfer(command, limit, &mut false)
    }

    fn transfer(&self, command: &[u8], limit: &Limit, may_have_run: &mut bool) -> DeviceResult<[u8; 60]> {
        let limit = limit.at_most(Duration::from_millis(120));
        self.check(&limit)?;
        let mut report = [0; 64];
        report[..2].copy_from_slice(&[2, 8 | self.target()]);
        report[2..].get_mut(..command.len()).ok_or_else(unconfirmed)?.copy_from_slice(command);
        self.hid.discard_input()?;
        self.check(&limit)?;
        *may_have_run = true;
        self.hid.write(&report, &limit)?;
        let route = Wrapping::ReportId(self.target());
        loop {
            self.check(&limit)?;
            if self.hid.read(&mut report, &limit)? != report.len() {
                return Err(unconfirmed());
            }
            if let Some([echo, status, data @ ..]) = route.reply(&report)
                && Some(echo) == command.first()
            {
                if *status != 0 {
                    *may_have_run = false;
                    return Err(unconfirmed());
                }
                self.check(&limit)?;
                return data.try_into().map_err(|_| unconfirmed());
            }
        }
    }

    // The property number isn't echoed. Do not accept a single late answer to another GET.
    pub(super) fn get<const N: usize>(&self, id: u8, limit: &Limit) -> DeviceResult<[u8; N]> {
        let read = || {
            let reply = self.exchange(&[2, id, 0], limit)?;
            // Mode and charging are single bytes. Padding can contain a previous reply.
            // Keep the width check on writable settings before a read-modify-write.
            if N == 1 && !matches!(id, 3 | 0x10) && reply[1..].iter().any(|&b| b != 0) {
                return Err(unconfirmed());
            }
            reply.first_chunk().copied().ok_or_else(unconfirmed)
        };
        let first = read()?;
        if first != read()? {
            return Err(unconfirmed());
        }
        Ok(first)
    }

    pub(super) fn paired(&self, limit: &Limit) -> DeviceResult<bool> {
        let Some(pid) = self.child else { return Ok(true) };
        Ok(optional(self.get(0x12, limit), limit)? == Some(pid.to_le_bytes()))
    }

    pub(super) fn onboard(&self, limit: &Limit) -> DeviceResult<()> {
        if !self.paired(limit)? || self.get(3, limit)? != [1] {
            return Err(DeviceError::bad_reply("Wake the controller and close other controller software."));
        }
        Ok(())
    }

    // Reading a whole table can take several radio turns. Check the target again just
    // before committing a change, even if we confirmed it at the start of the operation.
    fn before_write(&self, limit: &Limit) -> DeviceResult<()> {
        if self.child.is_some() {
            self.onboard(limit)?;
        }
        Ok(())
    }

    // Treat these values as kept. The short init command is padded with zeroes by the HID transport.
    pub(super) fn dead_zone(&self, init: u8, id: u8, value: u8, limit: &Limit) -> DeviceResult<()> {
        self.before_write(limit)?;
        self.exchange(&[1, init, 0], limit)?;
        self.exchange(&[1, id, 0, value], limit).map(|_| ())
    }

    pub(super) fn vibration(&self, id: u8, value: u8, limit: &Limit) -> DeviceResult<()> {
        self.before_write(limit)?;
        self.exchange(&[1, id, 0, value], limit).map(|_| ())
    }

    fn access<const N: usize, T>(&self, file: &File<N>, limit: &Limit, operation: impl FnOnce() -> DeviceResult<T>) -> DeviceResult<T> {
        let &File(id, handle) = file;
        let mut opened = false;
        if let Err(e) = self.transfer(&[0x0d, handle, id], limit, &mut opened) {
            // The controller can open a handle and lose the acknowledgement. A definite
            // refusal can mean another client owns it, so leave that handle alone.
            if opened && !e.is_lost() {
                let _ = self.exchange(&[5, 1, handle], &limit.cleanup(Duration::from_millis(120)));
            }
            return Err(e);
        }
        let result = operation();
        if result.as_ref().is_err_and(|e| e.is_lost()) {
            return result;
        }
        // Close even if the caller stopped in the middle of the two-part curve upload.
        self.exchange(&[5, 1, handle], &limit.cleanup(Duration::from_millis(120)))?;
        limit.check()?;
        result
    }

    pub(super) fn read<const N: usize>(&self, file: &File<N>, limit: &Limit) -> DeviceResult<[u8; N]> {
        let read = || {
            self.access(file, limit, || {
                let size = self.exchange(&[9, file.1], limit)?;
                if !exact_size::<N>(&size) {
                    return Err(unconfirmed());
                }
                let data = self.exchange(&[8, file.1], limit)?;
                if data.iter().skip(N).any(|b| *b != 0) {
                    return Err(unconfirmed());
                }
                data.first_chunk().copied().ok_or_else(unconfirmed)
            })
        };
        let first = read()?;
        if first != read()? {
            return Err(unconfirmed());
        }
        Ok(first)
    }

    // Only after the caller has read and checked the complete current file. The curve table
    // is treated as kept. Lighting and the host button routing table are passing.
    pub(super) fn write<const N: usize>(&self, file: &File<N>, data: &[u8; N], limit: &Limit) -> DeviceResult<()> {
        self.before_write(limit)?;
        self.access(file, limit, || {
            if file.0 == CURVES.0 {
                let size = self.exchange(&[9, file.1], limit)?;
                if !exact_size::<N>(&size) {
                    return Err(unconfirmed());
                }
            }
            let mut bytes = (N as u32).to_le_bytes().to_vec();
            bytes.extend(data);
            for (index, chunk) in bytes.chunks(60).enumerate() {
                let mut command = vec![if index == 0 { 6 } else { 7 }, file.1];
                command.extend(chunk);
                self.exchange(&command, limit)?;
            }
            Ok(())
        })?;
        self.onboard(limit)?;
        if self.read(file, limit)? != *data {
            return Err(unconfirmed());
        }
        Ok(())
    }
}
