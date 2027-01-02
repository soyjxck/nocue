// SPDX-License-Identifier: GPL-3.0-or-later
// OpenRGB, i2c_smbus/Windows/i2c_smbus_pawnio.cpp and
// Controllers/CorsairDRAMController/{CorsairDRAMControllerDetect.cpp,CorsairDRAMController.cpp} (GPL-2.0-or-later).
// PawnIO.Modules 0.2.12, SmbusI801.p and SmbusPIIX4.p, ioctl_smbus_xfer (LGPL-2.1-or-later).
use std::{io, marker::PhantomData, rc::Rc};

use nocue_core::{
    device::{DeviceError, DeviceResult, Fault},
    limit::{Limit, Stop},
};

use super::{Command, Module, Session, win};
use crate::{
    inventory::{Generation, Inventory},
    models::Model,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Address(u8);

impl Address {
    fn new(value: u8) -> Option<Self> {
        matches!(value, 0x18..=0x1F | 0x58..=0x5F).then_some(Self(value))
    }

    fn generation(self) -> Generation {
        if self.0 < 0x20 { Generation::Ddr5 } else { Generation::Ddr4 }
    }

    pub(crate) fn all(inventory: Inventory) -> impl Iterator<Item = Self> {
        // OpenLinkHub memory.go uses different address banks for the two generations.
        // Do not even try the DDR4 temperature sensors as lights on a known DDR4 PC.
        (0x18..=0x1F)
            .chain(0x58..=0x5F)
            .filter_map(Self::new)
            .filter(move |a| inventory.generation.is_none_or(|kind| kind == a.generation()))
    }
}

// Only probe can turn an address into a target for direct writes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Controller {
    address: Address,
    pub(crate) model: Model,
    pub(crate) firmware: String,
    pub(crate) tested: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Probe {
    Ready(Controller),
    Unsupported,
    Unreadable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Operation {
    Signature = 0x43,
    Model = 0x44,
    SelectInfo = 0x61,
    StartInfo = 0x21,
    InfoByte = 0x40,
    Checksum = 0x42,
    FirstBlock = 0x31,
    LastBlock = 0x32,
}

impl Operation {
    fn is_read(self) -> bool {
        match self {
            Self::Signature | Self::Model | Self::InfoByte | Self::Checksum => true,
            Self::SelectInfo | Self::StartInfo | Self::FirstBlock | Self::LastBlock => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Thermometer {
    slot: u8,
    generation: Generation,
}

// Leave the rest of the pass's 100 ms budget for the remaining modules.
const SENSOR_WAIT_MS: u32 = 20;

#[derive(Clone, Copy)]
enum Thermal {
    DeviceId,
    Configuration,
    Temperature,
}

impl Thermometer {
    fn register(self, op: Thermal) -> (u8, u8, u8) {
        use Generation::*;
        use Thermal::*;
        // JEDEC TSE2004av (e.g. MCP98244) registers are big-endian words.
        // Renesas SPD5118 MR0:1, MR26, MR49:50 are little-endian. Never select
        // a page, enable a sensor or address the EEPROM window at 0x80 and above.
        match (self.generation, op) {
            (Ddr4, DeviceId) => (0x18 + self.slot, 0x07, 3),
            (Ddr4, Configuration) => (0x18 + self.slot, 0x01, 3),
            (Ddr4, Temperature) => (0x18 + self.slot, 0x05, 3),
            (Ddr5, DeviceId) => (0x50 + self.slot, 0x00, 3),
            (Ddr5, Configuration) => (0x50 + self.slot, 0x1A, 2),
            (Ddr5, Temperature) => (0x50 + self.slot, 0x31, 3),
        }
    }

    fn all(generation: Generation) -> impl Iterator<Item = Self> {
        (0..8).map(move |slot| Self { slot, generation })
    }

    fn decode(self, raw: u16) -> Option<f64> {
        if raw == 0xFFFF || (self.generation == Generation::Ddr5 && raw & 0xE003 != 0) {
            return None;
        }
        // Bits 15:13 of a DDR4 reading are alarm flags. Both use a signed
        // 13-bit fixed-point field, with the two low bits reserved on DDR5.
        let signed = ((raw << 3) as i16) >> 3;
        let celsius = f64::from(signed) / 16.0;
        (-40.0..=125.0).contains(&celsius).then_some(celsius)
    }
}

// Only this module can construct the nine little-endian input cells for ioctl_smbus_xfer.
pub(super) struct Transfer([u8; 72]);

impl Transfer {
    fn new(address: Address, op: Operation, payload: &[u8]) -> DeviceResult<Self> {
        let mut bytes = [0u8; 72];
        bytes[0] = address.0;
        bytes[8] = u8::from(op.is_read());
        bytes[16] = op as u8;
        match (op, payload) {
            (Operation::Signature | Operation::Model | Operation::InfoByte | Operation::Checksum, [])
            | (Operation::SelectInfo | Operation::StartInfo, [0]) => bytes[24] = 2,
            (Operation::FirstBlock, [6, ..]) if payload.len() == 20 => bytes[24] = 5,
            (Operation::FirstBlock, [10 | 12, ..]) if payload.len() == 32 => bytes[24] = 5,
            (Operation::LastBlock, [_, _, _, _, _, _]) => bytes[24] = 5,
            _ => return Err(DeviceError::not_allowed("Invalid memory lighting command.")),
        }
        if bytes[24] == 5 {
            bytes[32] = payload.len() as u8;
            bytes[33..33 + payload.len()].copy_from_slice(payload);
        }
        Ok(Self(bytes))
    }

    fn thermal(sensor: Thermometer, op: Thermal) -> Self {
        let (address, register, protocol) = sensor.register(op);
        let mut bytes = [0u8; 72];
        bytes[0] = address;
        bytes[8] = 1; // always read
        bytes[16] = register;
        bytes[24] = protocol;
        Self(bytes)
    }

    pub(super) fn bytes(&self) -> &[u8; 72] {
        &self.0
    }
}

pub(super) enum Wait {
    Acquired,
    Abandoned,
    Busy,
}

pub(super) trait BusMutex: Send {
    fn wait(&self, milliseconds: u32) -> io::Result<Wait>;
    fn release(&self);
}

pub(super) struct Guard<'a>(&'a dyn BusMutex, PhantomData<Rc<()>>);

pub(super) fn lock(mutex: &dyn BusMutex, milliseconds: u32) -> DeviceResult<Guard<'_>> {
    match mutex.wait(milliseconds) {
        Ok(Wait::Acquired | Wait::Abandoned) => Ok(Guard(mutex, PhantomData)),
        Ok(Wait::Busy) => Err(DeviceError::timeout("The bus is busy.")),
        Err(_) => Err(DeviceError::lost("Could not lock the bus.")),
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        // Windows requires ReleaseMutex on the same thread.
        self.0.release();
    }
}

pub(crate) struct Bus {
    session: Session,
    mutex: Box<dyn BusMutex>,
    pub(crate) closed: Stop,
}

impl Bus {
    pub(crate) fn open(limit: &Limit) -> DeviceResult<Option<Self>> {
        let module = if win::amd() { Module::Piix4 } else { Module::I801 };
        let Some(session) = Session::open(module, Some(limit))? else { return Ok(None) };
        limit.check()?;
        let mutex = win::bus_mutex().map_err(|_| DeviceError::lost("Could not open the shared memory bus lock."))?;
        Ok(Some(Self { session, mutex, closed: Stop::new() }))
    }

    // The info cursor and split colour packets must stay intact across competing programs.
    fn acquire<'a>(&'a mut self, limit: &'a Limit, wait_ms: u32) -> DeviceResult<Transaction<'a>> {
        check(&self.closed, limit)?;
        let wait = limit.remaining().as_millis().min(u128::from(wait_ms)) as u32;
        let guard = lock(&*self.mutex, wait);
        check(&self.closed, limit)?;
        let guard = guard?;
        if self.session.module == Module::Piix4 {
            // A monitor may have switched the chipset mux since the last transfer.
            // Never write to a different bus or change the port on another program.
            let port = self.session.execute(Command::Piix4CurrentPort);
            check(&self.closed, limit)?;
            if port.map_err(|_| bad_reply())? != 0 {
                return Err(DeviceError::timeout("The memory bus is unavailable."));
            }
        }
        Ok(Transaction { session: &mut self.session, _guard: guard, limit, closed: &self.closed })
    }

    pub(crate) fn probe(&mut self, address: Address, inventory: Inventory, limit: &Limit) -> DeviceResult<Option<Probe>> {
        if inventory.generation.is_some_and(|kind| kind != address.generation()) {
            return Ok(None);
        }
        // CorsairDRAMControllerDetect.cpp, TestForCorsairDRAMController.
        let mut tx = self.acquire(limit, 50)?;
        if !matches!(tx.send(address, Operation::Signature, &[])?, Some(0x1A..=0x1C))
            || !matches!(tx.send(address, Operation::Model, &[])?, Some(1 | 3 | 4))
        {
            return Ok(None);
        }
        // Once both signature bytes match, a failed info read must still reserve this DIMM's number.
        let info = match tx.info(address) {
            Err(e) if e.fault == Fault::BadReply => return Ok(Some(Probe::Unreadable)),
            result => result?,
        };
        let Some(model) = Model::identify(&info, address.generation(), inventory) else { return Ok(Some(Probe::Unsupported)) };
        let firmware = format!("{}.{}.{}", info[9], info[8], u16::from_le_bytes([info[10], info[11]]));
        let tested = inventory.tested_kit && info[2..4] == [1, 7] && info[28] == 4;
        Ok(Some(Probe::Ready(Controller { address, model, firmware, tested })))
    }

    pub(crate) fn colors(&mut self, controller: &Controller, packet: &[u8], limit: &Limit) -> DeviceResult<()> {
        // CorsairDRAMController.cpp, SetColorsPerLED. Validate both pieces before sending either.
        let count = controller.model.layout.count();
        if packet.len() != 2 + 3 * count
            || packet.first().copied() != Some(count as u8)
            || packet.last().copied() != Some(crc8(&packet[..packet.len() - 1]))
        {
            return Err(DeviceError::not_allowed("Invalid memory colour packet."));
        }
        let (first, tail) = packet.split_at(packet.len().min(32));
        let mut tx = self.acquire(limit, 50)?;
        tx.send(controller.address, Operation::FirstBlock, first)?;
        if !tail.is_empty() {
            tx.send(controller.address, Operation::LastBlock, tail)?;
        }
        Ok(())
    }

    fn thermal_id(&mut self, sensor: Thermometer, limit: &Limit) -> DeviceResult<Option<u16>> {
        for attempt in 1..=3 {
            let mut tx = self.acquire(limit, SENSOR_WAIT_MS)?;
            match tx.read(sensor, Thermal::DeviceId) {
                Err(e) if e.fault == Fault::BadReply && attempt < 3 => continue,
                result => return result,
            }
        }
        Err(bad_reply())
    }

    pub(crate) fn thermometers(&mut self, kind: Generation, limit: &Limit) -> DeviceResult<Option<Vec<Thermometer>>> {
        let mut found = Vec::new();
        let mut answered = false;
        // Only an actual no-device reply is an empty socket. Never publish a
        // partial scan that would redirect an existing curve to another DIMM.
        for _ in 0..2 {
            for sensor in Thermometer::all(kind) {
                if found.contains(&sensor) {
                    continue;
                }
                if let Some(id) = self.thermal_id(sensor, limit)? {
                    answered = true;
                    if (kind == Generation::Ddr5 && id == 0x1851) || (kind == Generation::Ddr4 && id >> 8 == 0x22) {
                        found.push(sensor);
                    }
                }
            }
            if !answered {
                return Ok(None);
            }
        }
        found.sort_unstable_by_key(|sensor| sensor.slot);
        Ok(Some(found))
    }

    pub(crate) fn temperature(&mut self, sensor: Thermometer, limit: &Limit) -> DeviceResult<Option<f64>> {
        let mut tx = self.acquire(limit, SENSOR_WAIT_MS)?;
        let config = tx.read(sensor, Thermal::Configuration)?.ok_or_else(bad_reply)?;
        let disabled = match sensor.generation {
            Generation::Ddr4 => config & 0x0100 != 0,
            Generation::Ddr5 => config & 1 != 0,
        };
        if disabled {
            return Ok(None);
        }
        Ok(tx.read(sensor, Thermal::Temperature)?.and_then(|raw| sensor.decode(raw)))
    }
}

fn check(closed: &Stop, limit: &Limit) -> DeviceResult<()> {
    if closed.is_requested() {
        return Err(DeviceError::lost("The memory bus is closed."));
    }
    limit.check()
}

fn bad_reply() -> DeviceError {
    DeviceError::bad_reply("The memory controller did not answer correctly.")
}

struct Transaction<'a> {
    session: &'a mut Session,
    _guard: Guard<'a>,
    limit: &'a Limit,
    closed: &'a Stop,
}

impl Transaction<'_> {
    // CorsairDRAMController.cpp, ReadDeviceInfo. Only the two identification
    // selectors are allowed after the signature and before identity validation.
    fn info(&mut self, address: Address) -> DeviceResult<[u8; 32]> {
        self.send(address, Operation::SelectInfo, &[0])?;
        self.send(address, Operation::StartInfo, &[0])?;
        let mut info = [0u8; 32];
        for byte in &mut info {
            *byte = self.send(address, Operation::InfoByte, &[])?.ok_or_else(bad_reply)?;
        }
        if self.send(address, Operation::Checksum, &[])? != Some(crc8(&info)) {
            return Err(bad_reply());
        }
        Ok(info)
    }

    fn transfer(&mut self, transfer: Transfer, probe: bool) -> DeviceResult<Option<u64>> {
        check(self.closed, self.limit)?;
        let result = self.session.execute(Command::Transfer(transfer));
        check(self.closed, self.limit)?;
        match result {
            Ok(value) => Ok(Some(value)),
            Err(e) if e.raw_os_error() == Some(433) && probe => Ok(None),
            Err(e) if matches!(e.raw_os_error(), Some(170 | 1237)) => Err(DeviceError::timeout("The memory bus is busy.")),
            Err(_) => Err(bad_reply()),
        }
    }

    fn send(&mut self, address: Address, op: Operation, data: &[u8]) -> DeviceResult<Option<u8>> {
        let result = self.transfer(Transfer::new(address, op, data)?, op == Operation::Signature)?;
        if !op.is_read() {
            return Ok(None);
        }
        result.map(u8::try_from).transpose().map_err(|_| bad_reply())
    }

    fn read(&mut self, sensor: Thermometer, op: Thermal) -> DeviceResult<Option<u16>> {
        let Some(raw) = self.transfer(Transfer::thermal(sensor, op), matches!(op, Thermal::DeviceId))? else {
            return Ok(None);
        };
        let word = u16::try_from(raw).map_err(|_| bad_reply())?;
        match sensor.generation {
            Generation::Ddr4 => Ok(Some(word.swap_bytes())),
            Generation::Ddr5 if matches!(op, Thermal::Configuration) && word > 255 => Err(bad_reply()),
            Generation::Ddr5 => Ok(Some(word)),
        }
    }
}

pub(crate) fn crc8(bytes: &[u8]) -> u8 {
    let mut crc = 0;
    for byte in bytes {
        crc ^= byte;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x80 == 0 { 0 } else { 0x07 };
        }
    }
    crc
}

#[cfg(test)]
pub(super) mod tests;
