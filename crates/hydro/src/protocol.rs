// SPDX-License-Identifier: GPL-3.0-or-later
// liquidctl driver/hydro_platinum.py (_sequence, _send_command), Jonas Malaco and contributors, GPL-3.0-or-later.
// OpenLinkHub src/devices/elite/elite.go (transfer, nextSequence), Nikola Jurkovic, GPL-3.0-or-later.
// OpenRGB Controllers/CorsairHydroPlatinumController/CorsairHydroPlatinumController.{cpp,h}
// (SendMagic, SendColors, ComputePEC), Kasper and Nikola Jurkovic, GPL-2.0-or-later.
use nocue_core::{
    device::{DeviceError, DeviceResult, Fault},
    hid::HidConnection,
    limit::Limit,
};
use nocue_custody::Voice;
use nocue_hid::{Guard, SharedMutex};
use std::{
    cell::Cell,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crate::bus::{COOLING_WAIT, Port, port};

/// Offsets in the protocol exclude Windows' zero report id.
pub(super) type Packet = [u8; 64];
const GAP: Duration = Duration::from_millis(5);
const TIME: Duration = Duration::from_millis(100);

fn crc(bytes: &[u8]) -> u8 {
    let mut value = 0u8;
    for &b in bytes {
        value ^= b;
        for _ in 0..8 {
            value = (value << 1) ^ if value & 0x80 != 0 { 0x07 } else { 0 };
        }
    }
    value
}

pub(super) fn is_reply(report: &[u8]) -> bool {
    report.len() == 65 && report.starts_with(&[0, 0xff]) && report[2] >> 3 != 0 && crc(&report[2..]) == 0
}

pub(super) struct Wire {
    voice: Mutex<Option<Voice>>,
    mutex: Arc<SharedMutex>,
    port: Arc<Port>,
    closed: AtomicBool,
}

pub(super) struct Turn<'a> {
    wire: &'a Wire,
    voice: Voice,
    _guard: Guard<'a>,
    attempted: Cell<bool>,
}

impl Wire {
    pub fn new(voice: Voice, mutex: Arc<SharedMutex>) -> DeviceResult<Self> {
        let port = port(voice.info())?;
        Ok(Self { voice: Mutex::new(Some(voice)), mutex, port, closed: AtomicBool::new(false) })
    }

    pub fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) { Err(gone()) } else { limit.check() }
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let voice = self.voice.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(v) = voice {
            v.close()
        }
    }

    fn turn(&self, wait: Duration, limit: &Limit) -> DeviceResult<Option<Turn<'_>>> {
        self.check(limit)?;
        let guard = self.mutex.acquire(wait, limit, &self.closed)?;
        self.check(limit)?;
        let Some(guard) = guard else { return Ok(None) };
        let voice = self.voice.lock().unwrap_or_else(PoisonError::into_inner).clone().ok_or_else(gone)?;
        Ok(Some(Turn { wire: self, voice, _guard: guard, attempted: Cell::new(false) }))
    }

    pub fn cooling(&self, limit: &Limit) -> DeviceResult<Turn<'_>> {
        self.turn(COOLING_WAIT, limit)?.ok_or_else(|| DeviceError::timeout("Hydro cooler busy. Close other control software."))
    }

    pub fn lighting(&self, limit: &Limit) -> DeviceResult<Option<Turn<'_>>> {
        self.turn(Duration::from_millis(3), limit)
    }
}

fn gone() -> DeviceError {
    DeviceError::lost("The Hydro cooler is disconnected.")
}

fn conflict() -> DeviceError {
    DeviceError::bad_reply("Unexpected Hydro reply. Close other control software and reconnect the cooler.")
}

impl Turn<'_> {
    pub fn attempted(&self) -> bool {
        self.attempted.get()
    }

    pub fn send_pair(&self, first: Packet, second: Packet, limit: &Limit) -> DeviceResult<()> {
        self.wire.check(limit)?;
        // Do not start a split update with too little time even for the
        // mandatory silence. Neither cancellation nor unplugging can be ruled out.
        if limit.remaining() <= GAP * 2 {
            return Err(DeviceError::timeout("Too little time to set all three Hydro fans."));
        }
        self.send(first, limit)?;
        self.send(second, limit)?;
        Ok(())
    }

    // Never flush a reply from another program and then talk over it. Wait for
    // silence with the Corsair mutex held, also before the very first command.
    fn quiet(&self, duration: Duration, limit: &Limit) -> DeviceResult<()> {
        self.wire.check(limit)?;
        match self.voice.read(&mut [0; 65], &limit.at_most(duration)) {
            Err(e) if e.fault == Fault::Timeout => self.wire.check(limit),
            Err(e) => Err(e),
            Ok(_) => Err(conflict()),
        }
    }

    pub fn send(&self, packet: Packet, limit: &Limit) -> DeviceResult<Packet> {
        self.prepare(limit)?;
        self.transmit(packet, limit)
    }

    /// The sequence belongs to cooling too. Skip an optional packet if the frame
    /// deadline cannot accommodate a normal exchange, even after waiting for silence.
    pub fn send_light(&self, packet: Packet, limit: &Limit) -> DeviceResult<bool> {
        if limit.remaining() < GAP + TIME {
            return Ok(false);
        }
        self.prepare(limit)?;
        if limit.remaining() < TIME {
            return Ok(false);
        }
        self.transmit(packet, limit)?;
        Ok(true)
    }

    fn prepare(&self, limit: &Limit) -> DeviceResult<()> {
        let start = Instant::now();
        if let Err(e) = self.quiet(GAP, limit) {
            if !matches!(e.fault, Fault::Timeout | Fault::Stopped) {
                self.uncertain();
            }
            return Err(e);
        }
        // A driver may time out a little early. Even then, at least 5 ms since
        // the previous exchange must elapse before another write is issued.
        while start.elapsed() < GAP {
            self.wire.check(limit)?;
            thread::sleep(GAP.saturating_sub(start.elapsed()).min(limit.remaining()));
        }
        self.wire.check(limit)
    }

    fn transmit(&self, mut packet: Packet, limit: &Limit) -> DeviceResult<Packet> {
        let sequence = self.wire.port.next();
        packet[0] = 0x3f;
        packet[1] |= sequence << 3;
        packet[63] = crc(&packet[1..63]);
        let mut request = [0; 65];
        request[1..].copy_from_slice(&packet);
        // Finish just this exchange on ordinary shutdown so the sequence remains
        // usable for the lighting handback. Yielding ownership still cancels I/O.
        self.wire.check(limit)?;
        let io = limit.cleanup(limit.remaining().min(TIME));
        // Also retire the connection if a driver unwinds during a write.
        struct Pending<'a>(Option<&'a Turn<'a>>);
        impl Drop for Pending<'_> {
            fn drop(&mut self) {
                if let Some(turn) = self.0 {
                    turn.uncertain();
                }
            }
        }
        let mut pending = Pending(Some(self));
        let reply = self.exchange(&request, &io)?;
        self.wire.port.accepted(sequence);
        pending.0 = None;
        self.wire.check(limit)?;
        Ok(reply)
    }

    fn exchange(&self, request: &[u8; 65], limit: &Limit) -> DeviceResult<Packet> {
        self.wire.check(limit)?;
        self.attempted.set(true);
        self.voice.write(request, limit)?;
        self.wire.check(limit)?;
        let mut report = [0; 65];
        let length = self.voice.read(&mut report, limit)?;
        self.wire.check(limit)?;
        // The upper five bits are the running number. Captures show a status
        // packet even for writes. Do not treat the low feature bits as a counter.
        if length != 65 || !is_reply(&report) || report[2] >> 3 != request[2] >> 3 {
            return Err(conflict());
        }
        self.quiet(Duration::from_millis(1), limit)?;
        let mut reply = [0; 64];
        reply.copy_from_slice(&report[1..]);
        Ok(reply)
    }

    fn uncertain(&self) {
        // liquidctl keeps the sequence across invocations. OpenLinkHub and
        // OpenRGB start a fresh connection at 1. Neither gives a way to recover
        // a missing acknowledgement. Continue known numbers on a clean reopen,
        // but close and require a pause before starting afresh on ambiguity.
        self.wire.port.uncertain();
        self.wire.close();
    }
}
