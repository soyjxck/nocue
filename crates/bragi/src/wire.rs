// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/cc/cc.go and src/devices/lsh/lsh.go, transfer (GPL-3.0-or-later).
// SCIMITAR calibration from kodiakdirus/OpenLinkHub docs/icue-protocol-findings.md (GPL-3.0-or-later).
use crate::{File, Wrapping};
use nocue_core::{
    device::{DeviceError, DeviceResult, Fault},
    hid::{HidConnection, HidInfo},
    limit::Limit,
};
use nocue_hid::{Guard, SharedMutex};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, TryLockError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

struct Bus {
    hid: Box<dyn HidConnection>,
    mutex: Arc<SharedMutex>,
    serial: Mutex<()>,
    waiting: AtomicUsize,
    closed: AtomicBool,
    events: Mutex<VecDeque<Vec<u8>>>,
}

#[derive(Default)]
pub(super) struct Route {
    pub software: AtomicBool,
    pub generation: AtomicU64,
    pub stream: [Mutex<Option<(File, u64)>>; 3],
    /// Software-mode generation and whether the keyboard confirmed the Game Mode session.
    pub rapid: Mutex<Option<(u64, bool)>>,
}

/// Cloning shares one connection, turn on the wire, and the current target's mode.
/// Use `at` once for each other target behind the same connection.
#[derive(Clone)]
pub struct Wire {
    bus: Arc<Bus>,
    pub(super) address: Wrapping,
    pub(super) route: Arc<Route>,
}

pub(super) struct Turn<'a> {
    _shared: Option<Guard<'a>>,
    _local: MutexGuard<'a, ()>,
}

pub(super) enum Check<'a> {
    One,
    PreliminaryClose,
    Mode,
    Hotter(&'a dyn Fn(&[u8]) -> Option<i16>),
}

impl Wire {
    pub fn new(hid: Box<dyn HidConnection>, address: Wrapping, mutex: Arc<SharedMutex>) -> DeviceResult<Self> {
        address.check()?;
        // Reject missing, absurd or too short HID descriptors before allocating or sending anything.
        let valid = |n| (address.prefix_len() + 6..=1025).contains(&n);
        if !valid(hid.info().input_len) || !valid(hid.info().output_len) {
            return Err(DeviceError::bad_reply("Unexpected HID report size."));
        }
        let bus = Bus {
            hid,
            mutex,
            serial: Mutex::new(()),
            waiting: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            events: Mutex::default(),
        };
        Ok(Self { bus: Arc::new(bus), address, route: Arc::default() })
    }

    pub fn at(&self, address: Wrapping) -> DeviceResult<Self> {
        address.check()?;
        if std::mem::discriminant(&address) != std::mem::discriminant(&self.address) {
            return Err(DeviceError::not_allowed("This connection uses another report format."));
        }
        if address == self.address {
            return Ok(self.clone());
        }
        Ok(Self { bus: self.bus.clone(), address, route: Arc::default() })
    }

    pub fn info(&self) -> &HidInfo {
        self.bus.hid.info()
    }

    /// The oldest unrelated input seen while waiting for a reply on the command collection.
    /// Listen for keys on the independent vendor event collection (usage 2) with HidConnection::read.
    /// Never read from this wire's connection concurrently or log any event bytes.
    pub fn event(&self) -> Option<Vec<u8>> {
        self.bus.events.lock().unwrap_or_else(PoisonError::into_inner).pop_front()
    }

    pub fn close(&self) {
        if !self.bus.closed.swap(true, Ordering::AcqRel) {
            self.bus.hid.close();
        }
    }

    pub fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.bus.closed.load(Ordering::Acquire) { Err(DeviceError::lost("The device is closed.")) } else { limit.check() }
    }

    /// One operation, possibly several transactions. All share one wait budget for the Windows mutex.
    pub fn call<'a>(&'a self, limit: &'a Limit) -> Call<'a> {
        Call { wire: self, budget: limit, limit: limit.clone(), wait: Duration::from_millis(300) }
    }

    pub(super) fn turn(&self, wait: Duration, light: bool, limit: &Limit) -> DeviceResult<Option<Turn<'_>>> {
        let start = Instant::now();
        // Announce a waiting non-lighting request before it can block. A frame must yield between packets.
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Release);
            }
        }
        let _priority = (!light).then(|| {
            self.bus.waiting.fetch_add(1, Ordering::AcqRel);
            Waiting(&self.bus.waiting)
        });
        let local = loop {
            self.check(limit)?;
            if light && (self.bus.waiting.load(Ordering::Acquire) != 0 || start.elapsed() >= Duration::from_millis(15)) {
                return Ok(None);
            }
            match self.bus.serial.try_lock() {
                Ok(lock) => break lock,
                Err(TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1).min(limit.remaining())),
            }
        };
        let shared = self.bus.mutex.acquire(wait, limit, &self.bus.closed)?;
        self.check(limit)?;
        // Cooling and rescue carry on after their budget. Lighting can simply miss this frame.
        if light && shared.is_none() {
            return Ok(None);
        }
        Ok(Some(Turn { _shared: shared, _local: local }))
    }

    // A turn owns the entire transaction. Only idempotent operations can repeat after a timeout.
    pub(super) fn exchange(&self, command: &[u8], light: bool, retry: bool, check: Check<'_>, limit: &Limit) -> DeviceResult<Vec<u8>> {
        let Some(&echo) = command.first() else { return Err(DeviceError::not_allowed("Missing command.")) };
        let limit = limit.at_most(Duration::from_millis(if light { 80 } else { 500 }));
        let request = self.address.request(self.info().output_len, command)?;
        let send = |attempt: &Limit| {
            self.check(attempt)?;
            self.bus.hid.discard_input()?;
            self.check(attempt)?;
            self.bus.hid.write(&request, attempt)?;
            self.matching(echo, &check, attempt)
        };
        // A native read can wait until its deadline. Reserve the second half for the one permitted retry.
        let first = if retry { limit.at_most(limit.remaining() / 2) } else { limit.clone() };
        let mut reply = match send(&first) {
            Err(e) if retry && e.fault == Fault::Timeout => send(&limit)?,
            result => result?,
        };
        // A tool ignoring the shared mutex may put two replies with identical echoes in the queue.
        // Do not confirm conflicting modes or let a stale, colder measurement win.
        if matches!(check, Check::Mode | Check::Hotter(_)) {
            let probe = limit.at_most(Duration::from_millis(1));
            loop {
                let extra = match self.matching(echo, &check, &probe) {
                    Err(e) if e.fault == Fault::Timeout => break,
                    // Keep the sample in hand. The next command will see that the connection broke.
                    Err(e) if e.is_lost() && matches!(check, Check::Hotter(_)) => return Ok(reply),
                    result => result?,
                };
                match check {
                    Check::Mode if extra.first() != reply.first() => {
                        return Err(DeviceError::bad_reply("Conflicting device mode replies."));
                    }
                    Check::Hotter(value)
                        if extra.starts_with(&[0x10, 0]) && reply.starts_with(&[0x10, 0]) && value(&extra[2..]) > value(&reply[2..]) =>
                    {
                        reply = extra
                    }
                    _ => {}
                }
            }
        }
        self.check(&limit)?;
        Ok(reply)
    }

    fn matching(&self, echo: u8, check: &Check<'_>, limit: &Limit) -> DeviceResult<Vec<u8>> {
        let mut report = vec![0; self.info().input_len];
        loop {
            self.check(limit)?;
            let count = self.bus.hid.read(&mut report, limit)?;
            if count != report.len() {
                return Err(DeviceError::bad_reply("The device returned an incomplete report."));
            }
            if let Some(&[command, status, ref data @ ..]) = self.address.reply(&report)
                && command == echo
            {
                // Some keyboards report an already closed handle as 06. A final close must still succeed.
                if status != 0 && !(echo == 5 && status == 6 && matches!(check, Check::PreliminaryClose)) {
                    return Err(DeviceError::bad_reply(format!("The device rejected command {echo:02X} with status {status:02X}.")));
                }
                return Ok(data.to_vec());
            }
            let mut queue = self.bus.events.lock().unwrap_or_else(PoisonError::into_inner);
            if queue.len() >= 32 {
                queue.pop_front();
            }
            queue.push_back(report.clone());
        }
    }
}

pub struct Call<'a> {
    pub(super) wire: &'a Wire,
    budget: &'a Limit,
    pub(super) limit: Limit,
    pub(super) wait: Duration,
}

impl<'a> Call<'a> {
    pub(super) fn acquire(&mut self) -> DeviceResult<Turn<'a>> {
        let start = Instant::now();
        let held = self.wire.turn(self.wait, false, self.budget)?;
        self.wait = self.wait.saturating_sub(start.elapsed());
        // Keep both locks until the transaction ends. Even a silent device must yield the system
        // mutex before the other cooling drivers' 300 ms wait runs out. Waiting for it costs no hold time.
        self.limit = self.budget.at_most(Duration::from_millis(225));
        held.ok_or_else(|| DeviceError::timeout("The device is busy."))
    }
    pub(super) fn command(&self, bytes: &[u8]) -> DeviceResult<Vec<u8>> {
        self.wire.exchange(bytes, false, true, Check::One, &self.limit)
    }
    pub(super) fn write_once(&self, bytes: &[u8]) -> DeviceResult<()> {
        self.wire.exchange(bytes, false, false, Check::One, &self.limit).map(|_| ())
    }

    /// Passing. Login uses a fresh nonce supplied by the caller.
    pub fn login(&mut self, nonce: [u8; 4]) -> DeviceResult<()> {
        let _turn = self.acquire()?;
        self.login_once(nonce).map(|_| ())
    }
    /// Called with the turn already held. A lost reply may still have allocated a session.
    pub(super) fn login_once(&self, [a, b, c, d]: [u8; 4]) -> DeviceResult<Vec<u8>> {
        self.wire.exchange(&[0x1b, 1, a, b, c, d], false, false, Check::One, &self.limit)
    }
    /// Passing keepalive.
    pub fn ping(&mut self) -> DeviceResult<()> {
        let _turn = self.acquire()?;
        self.command(&[0x12]).map(|_| ())
    }

    /// A successful calibration changes the mouse's lift height. Never retry either command.
    pub fn scimitar_calibration(&mut self, start: bool) -> DeviceResult<()> {
        let info = self.wire.info();
        if self.wire.address != Wrapping::V1(0)
            || (info.vendor_id, info.product_id) != (0x1b1c, 0x1bdb)
            || (info.usage_page, info.usage, info.interface) != (0xff42, 1, Some(1))
            || (info.input_len, info.output_len) != (65, 65)
        {
            return Err(DeviceError::not_allowed("Connect the SCIMITAR RGB ELITE WIRELESS by cable to calibrate it."));
        }
        let _turn = self.acquire()?;
        if !self.wire.route.software.load(Ordering::Acquire) {
            return Err(DeviceError::not_allowed("The mouse must be in software mode for calibration."));
        }
        self.write_once(&[0x0a, if start { 1 } else { 2 }])
    }
}
