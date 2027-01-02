// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/cc/cc.go read, write, writeColor, setColorEndpoint; lsh/lsh.go read, writeColor;
// slipstream/slipstream.go and slipstreamV2/slipstreamV2.go read, getDevices;
// k70core/k70core.go writeColorBuffer, writeKeyAssignment; m55/m55.go writeColor, writeKeyAssignmentData;
// ccxt/ccxt.go read, resetLEDPorts; cduo/cduo.go read, setupCommanderDuo (GPL-3.0-or-later).
// OpenLinkHub src/devices/{hs80maxW,voidV2W,virtuosomaxW}/*.go writeColor (GPL-3.0-or-later).
use crate::{Call, Wire, Wrapping, wire::Check};
use nocue_core::{
    device::{DeviceError, DeviceResult, Fault},
    limit::Limit,
};
use std::{
    sync::{TryLockError, atomic::Ordering},
    time::Duration,
};

mod actuation;
mod time_warp;
pub use actuation::{Actuation, ActuationEdit};
mod rapid;
pub use rapid::{RapidEdit, RapidTrigger};
mod wireless_keys;
pub use wireless_keys::WirelessKeys;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WriteClass {
    Passing,
    Kept,
    Stored,
}

/// A firmware file handle. Several handles may be open at once at the same address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Handle {
    Zero,
    One,
    Two,
}

/// An openable file, its optional little-endian data type, and its write policy.
/// Read-only files have no write class. Stored data is readable only.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct File {
    id: u16,
    handle: Handle,
    kind: Option<u16>,
    class: Option<WriteClass>,
    data_length_only: bool,
}
impl File {
    pub const SPEEDS: Self = Self::read_only(0x17, Some(6));
    pub const LINK_SPEEDS: Self = Self::read_only(0x17, Some(0x25));
    pub const PORTS: Self = Self::read_only(0x1a, Some(9));
    pub const LEDS: Self = Self::read_only(0x20, Some(0xf));
    pub const TEMPERATURES: Self = Self::read_only(0x21, Some(0x10));
    pub const DEVICES: Self = Self::read_only(0x36, Some(0x21));
    pub const MODEL: Self = Self::read_only(0x40, None);
    pub const PAIRED: Self = Self::read_only(0x24, None);
    pub const DUTIES: Self = Self::passing(0x18, Some(7));
    pub const RGB: Self = Self::passing(0x22, Some(0x12)).on(Handle::Zero);
    /// Interleaved RGB with a type, in the file otherwise used for untyped planes.
    pub const RGB_01: Self = Self::passing(1, Some(0x12)).on(Handle::Zero);
    /// RGB with the same type prefix but only the pixel bytes counted in the length.
    pub const RGB_DATA_ONLY: Self = Self { data_length_only: true, ..Self::RGB };
    pub const PLANES: Self = Self::passing(1, None).on(Handle::Zero);
    pub const MONO: Self = Self::passing(0x10, None).on(Handle::Zero);
    pub const STATUS: Self = Self::passing(0x2e, Some(0x2b)).on(Handle::Zero);
    pub const BUTTONS: Self = Self::passing(2, None);
    pub const LED_TYPES: Self =
        Self { handle: Handle::One, data_length_only: false, id: 0x1e, kind: Some(0xd), class: Some(WriteClass::Kept) };
    pub const LED_COUNTS: Self =
        Self { handle: Handle::One, data_length_only: false, id: 0x1d, kind: Some(0xc), class: Some(WriteClass::Kept) };
    pub const fn read_only(id: u16, kind: Option<u16>) -> Self {
        Self { handle: Handle::One, data_length_only: false, id, kind, class: None }
    }
    pub const fn stored(number: u8) -> Self {
        Self { handle: Handle::One, data_length_only: false, id: 0x6d00 | number as u16, kind: None, class: Some(WriteClass::Stored) }
    }
    const fn passing(id: u16, kind: Option<u16>) -> Self {
        Self { handle: Handle::One, data_length_only: false, id, kind, class: Some(WriteClass::Passing) }
    }
    /// Frames use zero or one. Button maps use one or two. Other files keep their usual handle.
    #[must_use]
    pub const fn on(self, handle: Handle) -> Self {
        Self { handle, ..self }
    }

    pub const fn class(self) -> Option<WriteClass> {
        self.class
    }

    fn encode(self, data: &[u8]) -> DeviceResult<Vec<u8>> {
        let count = data
            .len()
            .checked_add(if self.kind.is_some() { 2 } else { 0 })
            .filter(|&n| n <= 65535)
            .ok_or_else(|| DeviceError::not_allowed("Too much data for one file."))?;
        let mut bytes = Vec::with_capacity(count + 4);
        let length = if self.data_length_only { data.len() } else { count };
        bytes.extend((length as u32).to_le_bytes());
        if let Some(kind) = self.kind {
            bytes.extend(kind.to_le_bytes());
        }
        bytes.extend(data);
        Ok(bytes)
    }
    fn decode(self, mut reply: Vec<u8>) -> DeviceResult<Vec<u8>> {
        if let Some(kind) = self.kind {
            if !reply.starts_with(&kind.to_le_bytes()) {
                return Err(DeviceError::bad_reply(format!("The device returned the wrong data for file {:02X}.", self.id)));
            }
            reply.drain(..2);
        }
        Ok(reply)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    pub commands: Vec<u8>,
    pub leds: u16,
}

type Temperature<'a> = &'a dyn Fn(&[u8]) -> Option<i16>;

// A file-info reply can have two metadata bytes before its little-endian length.
// Also support the original length-first layout. Never use a device-provided size to allocate or
// decide how much to write. Reject a conflicting high word in the overlapping layout.
fn has_size(reply: &[u8], expected: usize) -> bool {
    let Ok(size) = u32::try_from(expected) else { return false };
    let bytes = size.to_le_bytes();
    reply.get(2..6) == Some(bytes.as_slice()) || (reply.starts_with(&bytes) && reply.iter().skip(4).take(2).all(|&byte| byte == 0))
}

#[test]
fn recorded_reply_prefixes_are_independent_of_the_simulator() {
    // Add the Windows report ID to the published bytes. Only the IRONCLAW
    // length prefix needs padding to complete the little-endian size field.
    // LINK hub, OpenLinkHub #543. This is control traffic even with a nonzero status.
    let link = [0, 0x00, 0x00, 0x08, 0x03, 0x03, 0x0a];
    assert!(Wrapping::Link(0).is_control(&link));
    assert_eq!(Wrapping::Link(0).reply(&link), Some(&link[3..]));
    // Delido/signalrgb-plugins, Corsair_Bragi_Device.md, channel 1 response.
    let vanguard = [0, 0x00, 0x00, 0x01, 0x02, 0x00, 0x01, 0x00];
    let session = Wrapping::Session { target: 0, session: 1 };
    assert_eq!(session.reply(&vanguard), Some(&vanguard[4..]));
    // OpenMouse-Project/mouse-protocol, IRONCLAW wired-dpi-save.hex.
    let ironclaw = [0, 0x00, 0x09, 0x00, 0x08, 0x0e, 0x38, 0, 0, 0];
    let record = Wrapping::V1(0).reply(&ironclaw).unwrap();
    assert_eq!(&record[..2], &[9, 0]);
    assert!(has_size(&record[2..], 56));
    assert!(!has_size(&record[2..], 0x0e08));
}

#[test]
fn file_info_needs_the_entire_expected_size_in_one_layout() {
    assert!(has_size(&[0x87, 0, 0, 0], 135));
    assert!(has_size(&[0x87, 0, 0, 0, 0, 0, 0xfb], 135));
    assert!(has_size(&[0x52, 0x91, 0x87, 0, 0, 0, 0xfd], 135));
    assert!(has_size(&[0, 0, 0x50, 1, 0, 0], 336));
    for malformed in [
        &[][..],
        &[0x87, 0, 0],
        &[0x52, 0x91, 0x87, 0, 0],
        &[0x52, 0x91, 0x88, 0, 0, 0],
        &[0x52, 0x91, 0x87, 0, 0, 1],
        &[0x87, 0, 0, 0, 1, 0],
        &[0xff; 6],
    ] {
        assert!(!has_size(malformed, 135));
    }
}

impl Call<'_> {
    fn preliminary_close(&self, bytes: &[u8]) -> DeviceResult<()> {
        self.wire.exchange(bytes, false, true, Check::PreliminaryClose, &self.limit).map(|_| ())
    }

    /// A failed final close invalidates discovery or a write, but cannot undo a hot measurement.
    fn access<T>(&self, file: File, measurement: bool, operation: impl FnOnce() -> DeviceResult<T>) -> DeviceResult<T> {
        let h = file.handle as u8;
        let keyboard = file.on(Handle::One) == File::BUTTONS || file.is_actuation() || file == File::RAPID;
        if h != 1 && !(keyboard && h == 2) {
            return Err(DeviceError::not_allowed("This file cannot use the selected handle."));
        }
        self.with_handle(file, keyboard, measurement, operation)
    }

    fn with_handle<T>(
        &self,
        file: File,
        keyboard: bool,
        measurement: bool,
        operation: impl FnOnce() -> DeviceResult<T>,
    ) -> DeviceResult<T> {
        let [lo, hi] = file.id.to_le_bytes();
        let h = file.handle as u8;
        let busy = || DeviceError::not_allowed("This file handle is already used for lighting.");
        let stream = self.wire.route.stream[usize::from(h)].try_lock().map_err(|_| busy())?;
        if stream.is_some_and(|(_, epoch)| epoch == self.wire.route.generation.load(Ordering::Acquire)) {
            return Err(busy());
        }
        let close = [5, 1, h, lo, hi];
        if !keyboard {
            self.preliminary_close(&close)?;
        }
        self.command(&[0xd, h, lo, hi])?;
        let result = operation();
        if let Err(e) = &result
            && matches!(e.fault, Fault::ConnectionLost | Fault::Stopped)
        {
            return result;
        }
        match self.command(if keyboard { &close[..3] } else { &close }) {
            Err(e) if result.is_ok() && !measurement => Err(e),
            Err(e) if result.is_err() && matches!(e.fault, Fault::ConnectionLost | Fault::Stopped) => Err(e),
            _ => result,
        }
    }

    // Known-size keyboard records only. Never allocate from the reported length or retry a cursor advance.
    fn exact_record(&self, file: File, size: usize) -> DeviceResult<Vec<u8>> {
        let h = file.handle as u8;
        self.access(file, false, || {
            let invalid = || DeviceError::bad_reply("The keyboard returned an incomplete settings table.");
            let reply = self.command(&[9, h])?;
            if !has_size(&reply, size) {
                return Err(invalid());
            }
            let mut bytes = Vec::with_capacity(size);
            while bytes.len() < size {
                let part = self.wire.exchange(&[8, h], false, false, Check::One, &self.limit)?;
                if part.is_empty() {
                    return Err(invalid());
                }
                bytes.extend(part.into_iter().take(size - bytes.len()));
            }
            file.decode(bytes)
        })
    }

    fn read(&self, file: File, measurement: bool, temperature: Option<Temperature<'_>>) -> DeviceResult<Vec<u8>> {
        self.access(file, measurement, || {
            // The original v1 captures have only the handle. ccxt.go, cduo.go and lsh.go repeat the file.
            let [lo, hi] = file.id.to_le_bytes();
            let command = [8, file.handle as u8, lo, hi];
            let link = matches!(self.wire.address, Wrapping::Link(_));
            let repeat_file = link || matches!(self.wire.info().product_id, 0x0c2a | 0x0c56);
            let command = if repeat_file { &command[..] } else { &command[..2] };
            let check = temperature.map_or(Check::One, Check::Hotter);
            // A second read of a multi-report file advances its cursor, so never retry one in place.
            let reply = self.wire.exchange(command, false, !link, check, &self.limit)?;
            let mut data = file.decode(reply)?;
            if link && matches!(file, File::DEVICES | File::LINK_SPEEDS | File::TEMPERATURES) {
                // lsh.go read asks for a second report without a repeated type. Only the chain
                // can exceed the first report. A failed continuation cannot undo a measured value.
                match self.wire.exchange(command, false, false, Check::One, &self.limit) {
                    Ok(rest) => data.extend(rest),
                    Err(_) if measurement && file != File::DEVICES => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(data)
        })
    }
    pub fn discover(&mut self, file: File) -> DeviceResult<Vec<u8>> {
        let _turn = self.acquire()?;
        self.read(file, false, None)
    }
    pub fn measure(&mut self, file: File) -> DeviceResult<Vec<u8>> {
        let _turn = self.acquire()?;
        self.read(file, true, None)
    }
    /// Prefer a hotter valid coolant reading if two requests raced on another handle.
    pub fn temperatures(&mut self, hottest: impl Fn(&[u8]) -> Option<i16>) -> DeviceResult<Vec<u8>> {
        let _turn = self.acquire()?;
        self.read(File::TEMPERATURES, true, Some(&hottest))
    }

    fn write(&self, file: File, data: &[u8]) -> DeviceResult<()> {
        let bytes = file.encode(data)?;
        let size = self.wire.chunk_size();
        if file == File::DUTIES && bytes.len() > size {
            return Err(DeviceError::not_allowed("Too many duties for one report."));
        }
        self.access(file, false, || {
            for (i, chunk) in bytes.chunks(size).enumerate() {
                let mut packet = vec![if i == 0 { 6 } else { 7 }, file.handle as u8];
                packet.extend(chunk);
                self.write_once(&packet)?;
            }
            Ok(())
        })
    }
    /// Only transient files can be written without a read.
    pub fn passing(&mut self, file: File, data: &[u8]) -> DeviceResult<()> {
        if file.class != Some(WriteClass::Passing) {
            return Err(DeviceError::not_allowed("This file is not a temporary setting."));
        }
        let _turn = self.acquire()?;
        self.write(file, data)
    }

    /// Read both complete tables while holding the same turn. Keep every unselected port intact.
    /// No write if either file is malformed. Never offer port writes to the original controller.
    pub fn configure_ports(&mut self, n: usize, counts: bool, change: impl FnOnce(&mut [Port]) -> DeviceResult<()>) -> DeviceResult<bool> {
        let allowed = match self.wire.info().product_id {
            0x0c2a => n == 7,
            0x0c56 => n == 2,
            0x0c3f => (2..=25).contains(&n),
            _ => false,
        };
        if !allowed {
            return Err(DeviceError::not_allowed("This device has no adjustable lighting ports."));
        }
        let _turn = self.acquire()?;
        let invalid = || DeviceError::bad_reply("The lighting port settings are incomplete.");
        let read_table = |file: File| -> DeviceResult<Vec<u8>> {
            if !matches!(self.wire.address, Wrapping::Link(_)) {
                return self.read(file, false, None);
            }
            // lsh.go getLedDeviceTypes / readDeviceData opens these tables on handle zero before lighting.
            let [lo, hi] = file.id.to_le_bytes();
            self.command(&[0xd, 0, lo, hi])?;
            let result = self.command(&[8, 0]);
            self.command(&[5, 1, 0])?;
            file.decode(result?)
        };
        let types = read_table(File::LED_TYPES)?;
        let amounts = if counts { Some(read_table(File::LED_COUNTS)?) } else { None };
        if types.first() != Some(&(n as u8)) || amounts.as_ref().is_some_and(|v| v.first() != Some(&(n as u8)) || v.len() < n * 2 + 1) {
            return Err(invalid());
        }
        let mut old = Vec::with_capacity(n);
        let mut codes = types[1..].iter().copied();
        for i in 0..n {
            let size = usize::from(codes.next().ok_or_else(invalid)?);
            if size > 6 {
                return Err(invalid());
            }
            let commands: Vec<_> = codes.by_ref().take(size).collect();
            if commands.len() != size {
                return Err(invalid());
            }
            let leds = amounts.as_ref().map_or(0, |a| u16::from_le_bytes([a[1 + 2 * i], a[2 + 2 * i]]));
            if leds > 255 {
                return Err(invalid());
            }
            old.push(Port { commands, leds });
        }
        let mut new = old.clone();
        change(&mut new)?;
        if new == old {
            return Ok(false);
        }
        let mut new_types = vec![n as u8];
        let mut new_counts = vec![n as u8];
        for port in &new {
            if port.commands.len() > 6 || port.leds > 255 {
                return Err(DeviceError::not_allowed("Too many accessories on one port."));
            }
            new_types.push(port.commands.len() as u8);
            new_types.extend(&port.commands);
            new_counts.extend(port.leds.to_le_bytes());
        }
        if old.iter().zip(&new).any(|(a, b)| a.commands != b.commands) {
            self.write(File::LED_TYPES, &new_types)?;
        }
        if counts && old.iter().zip(&new).any(|(a, b)| a.leds != b.leds) {
            self.write(File::LED_COUNTS, &new_counts)?;
        }
        if self.wire.info().product_id == 0x0c56 {
            // setupCommanderDuo leaves the controller 100 ms before the reset.
            let end = std::time::Instant::now() + Duration::from_millis(100);
            while std::time::Instant::now() < end {
                self.wire.check(&self.limit)?;
                std::thread::sleep(self.limit.remaining().min(Duration::from_millis(5)));
            }
        }
        self.write_once(&[0x15, 1])?;
        Ok(true)
    }

    /// Raw file 24, including its first two bytes. getDevices reads the child count at payload
    /// offset 5 (v1) or 7 (session), i.e. byte 2 after stripping the wrapping in both cases.
    /// The v2 read loop still uses offset 5. Follow getDevices and the v1 loop rather than
    /// trusting a possible data type as a report count. Zero is a valid empty receiver.
    pub fn paired(&mut self) -> DeviceResult<Vec<u8>> {
        let _turn = self.acquire()?;
        self.preliminary_close(&[5, 1, 0])?;
        self.command(&[0xd, 0, 0x24])?;
        let result = (|| {
            self.command(&[9, 0, 0x24])?;
            let next = || self.wire.exchange(&[8, 0, 0x24], false, false, Check::One, &self.limit);
            let mut first = next()?;
            let n = first.get(2).copied().filter(|&v| v <= 7).ok_or_else(|| DeviceError::bad_reply("Invalid receiver list length."))?;
            for _ in 1..n {
                first.extend(next()?);
            }
            Ok(first)
        })();
        if result.as_ref().is_err_and(|e: &DeviceError| e.is_lost() || e.fault == Fault::Stopped) {
            return result;
        }
        self.command(&[5, 1, 0])?;
        result
    }
}

impl Wire {
    fn chunk_size(&self) -> usize {
        self.info().output_len - self.address.prefix_len() - 2
    }

    /// Show an already encoded colour buffer. Return false when a frame was dropped.
    /// Other handles can interrupt the stream between any two packets.
    pub fn frame(&self, file: File, data: &[u8], limit: &Limit) -> DeviceResult<bool> {
        self.check(limit)?;
        let h = file.handle as u8;
        if h > 1
            || !matches!(file.on(Handle::Zero), File::RGB | File::RGB_01 | File::RGB_DATA_ONLY | File::PLANES | File::MONO | File::STATUS)
        {
            return Err(DeviceError::not_allowed("This file cannot show colours."));
        }
        let mut stream = match self.route.stream[usize::from(h)].try_lock() {
            Ok(held) => held,
            Err(TryLockError::WouldBlock) => return Ok(false),
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
        };
        let bytes = file.encode(data)?;
        let epoch = self.route.generation.load(Ordering::Acquire);
        let step = |command: &[u8], check| -> DeviceResult<bool> {
            let Some(_turn) = self.turn(Duration::from_millis(10), true, limit)? else { return Ok(false) };
            if !self.route.software.load(Ordering::Acquire) || self.route.generation.load(Ordering::Acquire) != epoch {
                return Ok(false);
            }
            self.exchange(command, true, false, check, limit)?;
            Ok(true)
        };
        // A partially delivered frame invalidates the stream. Open a clean one on the next try.
        // Some setColorEndpoint versions close handle 1 before opening 0. Close the actual stream
        // handle, as in the measured v1 protocol. Interrupting an unrelated speed file is unsafe.
        if stream.take() != Some((file, epoch)) {
            let [lo, hi] = file.id.to_le_bytes();
            if !step(&[5, 1, h], Check::PreliminaryClose)? || !step(&[0xd, h, lo, hi], Check::One)? {
                return Ok(false);
            }
        }
        for (index, chunk) in bytes.chunks(self.chunk_size()).enumerate() {
            let mut packet = vec![if index == 0 { 6 } else { 7 }, h];
            packet.extend(chunk);
            if !step(&packet, Check::One)? {
                return Ok(false);
            }
        }
        *stream = Some((file, epoch));
        Ok(true)
    }
}
