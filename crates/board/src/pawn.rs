// SPDX-License-Identifier: GPL-3.0-or-later
// PawnIO, PawnIO/include/pawnio_um.h and PawnIO/src/vm.cpp (GPL-2.0-or-later).
// PawnIO, PawnIOLib/PawnIOLib.cpp (LGPL-2.1-or-later), buffered request layout.
// PawnIO.Modules 0.2.12, IntelMSR.p, AMDFamily10.p, AMDFamily17.p, SmbusPIIX4.p (LGPL-2.1-or-later).
use std::io;

use nocue_core::{
    device::{DeviceError, DeviceResult},
    limit::Limit,
};

pub(crate) mod bus;
mod cpu;
#[allow(unsafe_code)]
mod win;

pub(crate) use cpu::Processor;
use cpu::average_clock;
#[cfg(test)]
pub(crate) use cpu::package_temperature;
pub(crate) use win::{Clock, cpu_times, firmware, memory_load};

/// Checks the service registration without starting anything or opening a device.
pub fn memory_driver_installed() -> bool {
    win::installed()
}

pub(crate) fn sensor_access() -> bool {
    memory_driver_installed() && win::administrator()
}

// CTL_CODE(41394, function, METHOD_BUFFERED, FILE_ANY_ACCESS)
const LOAD: u32 = (41394 << 16) | (0x821 << 2);
const EXECUTE: u32 = (41394 << 16) | (0x841 << 2);

trait File: Send {
    fn control(&mut self, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Module {
    I801,
    Piix4,
    IntelMsr,
    Amd10 { family: u16, model: u8 },
    Amd17,
}

impl Module {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Amd10 { .. } => include_bytes!("../modules/AMDFamily10.bin"),
            Self::Amd17 => include_bytes!("../modules/AMDFamily17.bin"),
            Self::Piix4 => include_bytes!("../modules/SmbusPIIX4.bin"),
            Self::I801 => include_bytes!("../modules/SmbusI801.bin"),
            Self::IntelMsr => include_bytes!("../modules/IntelMSR.bin"),
        }
    }

    fn verify(self, bytes: &[u8]) -> DeviceResult<()> {
        let expected = match self {
            Self::Amd10 { .. } => [
                0x64, 0x43, 0x08, 0x0b, 0x29, 0x68, 0x47, 0x4f, 0xfb, 0xc3, 0x8a, 0xa4, 0x35, 0x6c, 0xc5, 0x6f, 0x96, 0x64, 0x34, 0x9f,
                0xa4, 0xb9, 0x17, 0xaf, 0xdb, 0x33, 0x02, 0x7d, 0x6b, 0xb5, 0x05, 0x25,
            ],
            Self::Amd17 => [
                0xda, 0xe7, 0x46, 0x15, 0x76, 0x1b, 0x78, 0xbd, 0xf0, 0x64, 0xdf, 0xb3, 0xe1, 0x36, 0x25, 0x2d, 0xdc, 0xc6, 0xfc, 0x72,
                0x7d, 0x88, 0xf1, 0x47, 0x38, 0xd0, 0xe5, 0x80, 0x0d, 0x42, 0x7a, 0x91,
            ],
            Self::Piix4 => [
                0x91, 0xf9, 0xb4, 0xb1, 0xc3, 0x9e, 0x3d, 0x39, 0x9c, 0xe4, 0x84, 0x77, 0xa8, 0x9d, 0x8f, 0x6b, 0xd3, 0xe5, 0x8a, 0x22,
                0x41, 0x06, 0x4a, 0x4d, 0xae, 0xc3, 0xa1, 0x51, 0x3d, 0xff, 0x56, 0xe5,
            ],
            Self::I801 => [
                0xa0, 0xf7, 0xd0, 0x66, 0xe7, 0xef, 0xda, 0x28, 0xc0, 0xe7, 0x54, 0xc1, 0xf5, 0x2d, 0xbd, 0x8d, 0xc2, 0x80, 0xd3, 0x88,
                0xba, 0x85, 0x75, 0xb5, 0x14, 0xa8, 0x0c, 0xb6, 0x74, 0x90, 0x53, 0x0c,
            ],
            Self::IntelMsr => [
                0x30, 0xa5, 0xa3, 0x02, 0x28, 0x3d, 0xe1, 0xe0, 0x80, 0xdf, 0xee, 0x99, 0xe6, 0x86, 0xec, 0xa9, 0x1d, 0x7e, 0x53, 0xe9,
                0x11, 0x09, 0x5c, 0xb9, 0x1a, 0x32, 0x0f, 0xb9, 0x61, 0xf1, 0xce, 0x12,
            ],
        };
        if win::sha256(bytes) != Some(expected) {
            return Err(DeviceError::bad_reply("The signed PawnIO module failed its integrity check. Reinstall noCUE."));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
#[repr(u32)]
enum Msr {
    PackageStatus = 0x1B1,
    TemperatureTarget = 0x1A2,
    IntelEnergyUnit = 0x606,
    IntelEnergy = 0x611,
    AmdEnergyUnit = 0xC0010299,
    AmdEnergy = 0xC001029B,
}

enum Command {
    Transfer(bus::Transfer),
    Piix4CurrentPort,
    Read(Msr),
    AmdControlTemperature,
}

struct Session {
    module: Module,
    file: Box<dyn File>,
}

impl Session {
    fn open(module: Module, limit: Option<&Limit>) -> DeviceResult<Option<Self>> {
        Self::try_open(module, limit, memory_driver_installed(), win::administrator, win::open)
    }

    fn try_open(
        module: Module,
        limit: Option<&Limit>,
        installed: bool,
        admin: impl FnOnce() -> bool,
        open: impl FnOnce() -> io::Result<Box<dyn File>>,
    ) -> DeviceResult<Option<Self>> {
        let check = || limit.map_or(Ok(()), Limit::check);
        check()?;
        if !installed || !admin() {
            return Ok(None);
        }
        let bytes = module.bytes();
        module.verify(bytes)?;

        check()?;
        let mut file = match open() {
            Ok(file) => file,
            Err(error) => return Self::open_error(error),
        };
        check()?;
        match file.control(LOAD, bytes, &mut []) {
            Ok(0) => Ok(Some(Self { module, file })),
            Ok(_) => Err(DeviceError::bad_reply("PawnIO returned unexpected data while loading a module.")),
            Err(error) => Self::open_error(error),
        }
    }

    fn open_error(error: io::Error) -> DeviceResult<Option<Self>> {
        // Missing, inaccessible or unsupported on this platform.
        if matches!(error.raw_os_error(), Some(2 | 3 | 5 | 50 | 433)) {
            Ok(None)
        } else {
            Err(DeviceError::lost("Could not load a module. Check the PawnIO installation."))
        }
    }

    fn execute(&mut self, command: Command) -> io::Result<u64> {
        // PawnIO takes a zero-padded 32-byte function name, then little-endian 64-bit cells.
        let mut request = [0u8; 32 + 9 * 8];
        let mut reply = [0u8; 5 * 8];
        let (input, output) = match (self.module, command) {
            (Module::Piix4, Command::Piix4CurrentPort) => {
                // SmbusPIIX4.p, ioctl_piix4_port_sel. -1 only asks which port is selected.
                let function = b"ioctl_piix4_port_sel";
                request[..function.len()].copy_from_slice(function);
                request[32..40].copy_from_slice(&(-1i64).to_le_bytes());
                (&request[..40], &mut reply[..8])
            }
            (Module::I801 | Module::Piix4, Command::Transfer(transfer)) => {
                request[..16].copy_from_slice(b"ioctl_smbus_xfer");
                request[32..].copy_from_slice(transfer.bytes());
                (&request[..], &mut reply[..])
            }
            (Module::Amd10 { family: 0x15, model: 0x60..=0x7F }, Command::AmdControlTemperature) => {
                // AMDFamily10.p permits this SMU read only on these models.
                let name = b"ioctl_read_smu";
                request[..name.len()].copy_from_slice(name);
                request[32..40].copy_from_slice(&0xD8200CA4u64.to_le_bytes());
                (&request[..40], &mut reply[..8])
            }
            (Module::Amd10 { family: 0x10..=0x16, .. }, Command::AmdControlTemperature) => {
                let name = b"ioctl_read_miscctl";
                request[..name.len()].copy_from_slice(name);
                // CPU 0, reported temperature control register.
                request[40..48].copy_from_slice(&0xA4u64.to_le_bytes());
                (&request[..48], &mut reply[..8])
            }
            (Module::Amd17, Command::AmdControlTemperature) => {
                request[..14].copy_from_slice(b"ioctl_read_smn");
                request[32..40].copy_from_slice(&0x59800u64.to_le_bytes());
                (&request[..40], &mut reply[..8])
            }
            (
                Module::IntelMsr,
                Command::Read(msr @ (Msr::PackageStatus | Msr::TemperatureTarget | Msr::IntelEnergyUnit | Msr::IntelEnergy)),
            )
            | (Module::Amd17, Command::Read(msr @ (Msr::AmdEnergyUnit | Msr::AmdEnergy))) => {
                request[..14].copy_from_slice(b"ioctl_read_msr");
                request[32..40].copy_from_slice(&(msr as u64).to_le_bytes());
                (&request[..40], &mut reply[..8])
            }
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        if self.file.control(EXECUTE, input, output)? != output.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(u64::from_le_bytes(*reply.first_chunk().ok_or(io::ErrorKind::InvalidData)?))
    }
}

#[cfg(test)]
pub(crate) mod tests;
