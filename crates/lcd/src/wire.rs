// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::{
        Arc, Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use nocue_core::{
    device::{DeviceError, DeviceResult},
    hid::HidConnection,
    limit::Limit,
};

/// The report ids come first. Whatever a device wants beyond this length is zero.
pub const PACKET: usize = 1024;
pub const COMMAND: usize = 4;

const PACKET_TIME: Duration = Duration::from_millis(500);

/// One open connection to a device. Everybody who talks to that device takes turns, also through different connections, so that nothing
/// gets between the packets of a picture.
pub struct Wire {
    hid: Box<dyn HidConnection>,
    /// For messages.
    name: &'static str,
    /// Held while a picture or a command is on its way.
    turn: Arc<Mutex<()>>,
    /// The handle is dead or closed and must not be used again.
    lost: AtomicBool,
}

pub type Turn<'a> = MutexGuard<'a, ()>;

impl Wire {
    pub fn new(hid: Box<dyn HidConnection>, name: &'static str, turn: Arc<Mutex<()>>) -> Self {
        Self { hid, name, turn, lost: AtomicBool::new(false) }
    }

    /// Waits for whoever is using the device, but no longer than the limit.
    pub fn turn(&self, limit: &Limit) -> DeviceResult<Turn<'_>> {
        loop {
            self.alive()?;
            limit.check()?;
            match self.turn.try_lock() {
                Ok(turn) => return Ok(turn),
                Err(TryLockError::Poisoned(turn)) => return Ok(turn.into_inner()),
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    fn alive(&self) -> DeviceResult<()> {
        if self.lost.load(Ordering::SeqCst) { Err(DeviceError::lost(format!("The {} was disconnected.", self.name))) } else { Ok(()) }
    }

    /// Before and after every report: a dead handle is not touched again, and a lost connection is remembered and reported in our own words.
    fn exchange(&self, limit: &Limit, action: impl FnOnce(&Limit) -> DeviceResult<()>) -> DeviceResult<()> {
        self.alive()?;
        limit.check()?;
        let result = action(&limit.at_most(PACKET_TIME));
        if result.as_ref().is_err_and(DeviceError::is_lost) {
            self.lost.store(true, Ordering::SeqCst);
            return self.alive();
        }
        result
    }

    /// One output report that begins with these bytes.
    pub fn write(&self, _: &Turn<'_>, begin: &[u8], limit: &Limit) -> DeviceResult<()> {
        if begin.len() == self.hid.info().output_len {
            return self.exchange(limit, |limit| self.hid.write(begin, limit));
        }
        let mut packet = vec![0; self.hid.info().output_len.max(PACKET)];
        packet[..begin.len()].copy_from_slice(begin);
        self.exchange(limit, |limit| self.hid.write(&packet, limit))
    }

    /// A setting: a feature report.
    pub fn set(&self, _: &Turn<'_>, command: u8, value: u8, limit: &Limit) -> DeviceResult<()> {
        let mut report = vec![0; self.hid.info().feature_len.max(COMMAND)];
        report[..COMMAND].copy_from_slice(&[0x03, command, value, 0x01]);
        self.exchange(limit, |limit| self.hid.set_feature(&report, limit))
    }

    /// Asks for a feature report. The answer begins with its number.
    pub fn ask(&self, _: &Turn<'_>, report: u8, limit: &Limit) -> DeviceResult<Vec<u8>> {
        let mut answer = vec![0; self.hid.info().feature_len.max(COMMAND)];
        answer[0] = report;
        self.exchange(limit, |limit| self.hid.get_feature(&mut answer, limit))?;
        if answer[0] != report {
            return Err(DeviceError::bad_reply(format!("The {} gave an answer to another question.", self.name)));
        }
        Ok(answer)
    }

    pub fn close(&self) {
        self.lost.store(true, Ordering::SeqCst);
        self.hid.close();
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.close();
    }
}
