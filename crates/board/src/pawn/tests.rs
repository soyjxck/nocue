// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

#[test]
fn embedded_binaries_match_and_a_one_bit_change_is_rejected() {
    for module in [Module::IntelMsr, Module::I801, Module::Amd10 { family: 0x15, model: 0 }, Module::Amd17, Module::Piix4] {
        assert!(module.verify(module.bytes()).is_ok());
        let mut altered = module.bytes().to_vec();
        altered[0] ^= 1;
        assert!(module.verify(&altered).is_err());
    }
}

use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Default)]
pub(crate) struct Fake(Arc<Mutex<State>>);

#[derive(Default)]
pub(crate) struct State {
    pub(crate) dimms: std::collections::BTreeMap<u8, Dimm>,
    pub(crate) calls: Vec<Call>,
    pub(crate) registers: Vec<u64>,
    pub(crate) package: Option<u64>,
    pub(crate) unit: Option<u64>,
    pub(crate) energy: Option<u64>,
    pub(crate) smn: Option<u64>,
    pub(crate) port: u64,
    pub(crate) target: Option<u64>,
    pub(crate) before: Option<Before>,
    pub(crate) reply_size: Option<usize>,
    pub(crate) override_reply: Option<u64>,
    pub(crate) busy: bool,
    pub(crate) busy_for_ms: u32,
    pub(crate) abandoned: bool,
    pub(crate) held: bool,
    pub(crate) waits: usize,
    pub(crate) last_wait: Option<u32>,
    pub(crate) thermal: std::collections::BTreeMap<(u8, u8), u64>,
    pub(crate) releases: usize,
    pub(crate) mutex_drops: usize,
    pub(crate) file_drops: usize,
    pub(crate) opens: usize,
    loads: usize,
    pub(crate) load_error: Option<i32>,
}

type Before = Box<dyn FnMut(&Call) -> io::Result<()> + Send>;

#[derive(Debug)]
pub(crate) struct Call {
    pub(crate) address: u8,
    pub(crate) read: bool,
    pub(crate) register: u8,
    pub(crate) protocol: u64,
    pub(crate) data: [u8; 40],
}

pub(crate) struct Dimm {
    pub(crate) signature: [u8; 2],
    pub(crate) info: [u8; 32],
    pub(crate) corrupt: bool,
    cursor: usize,
}

impl Dimm {
    pub(crate) fn new(pid: u16) -> Self {
        let mut info = [0; 32];
        info[..2].copy_from_slice(&0x1B1Cu16.to_le_bytes());
        info[2..4].copy_from_slice(&pid.to_le_bytes());
        info[8..12].copy_from_slice(&[2, 1, 9, 0]);
        info[28] = 4;
        Self { signature: [0x1C, 4], info, corrupt: false, cursor: 0 }
    }

    fn reply(&mut self, call: &Call) -> u64 {
        let byte = match (call.read, call.register) {
            (true, 0x43) => self.signature[0],
            (true, 0x44) => self.signature[1],
            (false, 0x61) => 0,
            (false, 0x21) => {
                self.cursor = 0;
                0
            }
            (true, 0x40) => {
                let result = self.info[self.cursor];
                self.cursor += 1;
                result
            }
            (true, 0x42) => bus::crc8(&self.info) ^ u8::from(self.corrupt),
            (false, 0x31 | 0x32) => 0,
            _ => panic!("unexpected transfer {call:?}"),
        };
        u64::from(byte)
    }
}

impl Fake {
    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn session(&self, module: Module, installed: bool, admin: bool) -> DeviceResult<Option<Session>> {
        Session::try_open(
            module,
            None,
            installed,
            || admin,
            || {
                self.state().opens += 1;
                Ok(Box::new(FakeFile { board: self.clone(), module, loaded: false }))
            },
        )
    }

    pub(crate) fn intel(&self, installed: bool, admin: bool) -> Option<Processor> {
        self.session(Module::IntelMsr, installed, admin).ok().flatten().map(|s| Processor::new(s, None))
    }
}

struct FakeFile {
    board: Fake,
    module: Module,
    loaded: bool,
}

impl Drop for FakeFile {
    fn drop(&mut self) {
        self.board.state().file_drops += 1;
    }
}

impl File for FakeFile {
    fn control(&mut self, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        let mut state = self.board.state();
        if code == 0xA1B22084 {
            assert!(!self.loaded);
            assert_eq!(input, self.module.bytes());
            assert!(output.is_empty());
            state.loads += 1;
            if let Some(error) = state.load_error {
                return Err(io::Error::from_raw_os_error(error));
            }
            self.loaded = true;
            return Ok(0);
        }
        assert!(self.loaded);
        assert_eq!(code, 0xA1B22104);
        let name: &[u8] = match self.module {
            Module::IntelMsr => b"ioctl_read_msr",
            Module::Amd10 { family: 0x15, model: 0x60..=0x7F } => b"ioctl_read_smu",
            Module::Amd10 { .. } => b"ioctl_read_miscctl",
            Module::Amd17 if input.starts_with(b"ioctl_read_smn") => b"ioctl_read_smn",
            Module::Amd17 => b"ioctl_read_msr",
            Module::Piix4 if input.starts_with(b"ioctl_piix4_port_sel") => b"ioctl_piix4_port_sel",
            Module::I801 | Module::Piix4 => b"ioctl_smbus_xfer",
        };
        assert_eq!(&input[..name.len()], name);
        assert!(input[name.len()..32].iter().all(|&b| b == 0));
        let cell = |i: usize| u64::from_le_bytes(input[32 + 8 * i..40 + 8 * i].try_into().unwrap());
        let value = match self.module {
            Module::Piix4 if name == b"ioctl_piix4_port_sel" => {
                assert_eq!((input.len(), output.len()), (40, 8));
                assert_eq!(cell(0), u64::MAX);
                assert!(state.held);
                state.port
            }
            Module::Amd10 { .. } => {
                assert!(state.held);
                assert_eq!(output.len(), 8);
                if name == b"ioctl_read_smu" {
                    assert_eq!(input.len(), 40);
                    assert_eq!(cell(0), 0xD8200CA4);
                    state.registers.push(cell(0));
                } else {
                    assert_eq!(input.len(), 48);
                    assert_eq!((cell(0), cell(1)), (0, 0xA4));
                    state.registers.push(cell(1));
                }
                state.smn.ok_or_else(|| io::Error::from_raw_os_error(5))?
            }
            Module::IntelMsr | Module::Amd17 => {
                assert_eq!((input.len(), output.len()), (40, 8));
                state.registers.push(cell(0));
                match cell(0) {
                    0x1B1 => state.package,
                    0x1A2 => state.target,
                    0x606 | 0xC0010299 => state.unit,
                    0x611 | 0xC001029B => state.energy,
                    0x59800 => {
                        assert_eq!(self.module, Module::Amd17);
                        assert_eq!(name, b"ioctl_read_smn");
                        assert!(state.held);
                        state.smn
                    }
                    _ => panic!("unexpected register"),
                }
                .ok_or_else(|| io::Error::from_raw_os_error(5))?
            }
            Module::I801 | Module::Piix4 => {
                assert_eq!((input.len(), output.len()), (104, 40));
                assert!(state.held);
                assert!(cell(1) <= 1);
                let call = Call {
                    address: cell(0).try_into().unwrap(),
                    read: cell(1) == 1,
                    register: cell(2).try_into().unwrap(),
                    protocol: cell(3),
                    data: input[64..].try_into().unwrap(),
                };
                let thermal =
                    matches!((call.address, call.register), (0x50..=0x57, 0x00 | 0x1a | 0x31) | (0x18..=0x1f, 0x01 | 0x05 | 0x07));
                if thermal {
                    assert!(call.read);
                    assert_eq!(call.protocol, if call.register == 0x1a { 2 } else { 3 });
                } else {
                    assert!(matches!(call.address, 0x18..=0x1f | 0x58..=0x5f));
                    assert_eq!(call.protocol, if matches!(call.register, 0x31 | 0x32) { 5 } else { 2 });
                }
                if call.protocol != 5 {
                    assert_eq!(call.data, [0; 40]);
                }
                let result = if let Some(before) = &mut state.before { before(&call) } else { Ok(()) };
                let response = match state.override_reply {
                    Some(value) => Some(value),
                    None if thermal => state.thermal.get(&(call.address, call.register)).copied(),
                    None if result.is_ok() => state.dimms.get_mut(&call.address).map(|dimm| dimm.reply(&call)),
                    None => None,
                };
                state.calls.push(call);
                result?;
                response.ok_or_else(|| io::Error::from_raw_os_error(433))?
            }
        };
        output[..8].copy_from_slice(&value.to_le_bytes());
        Ok(state.reply_size.unwrap_or(output.len()))
    }
}

fn unavailable(installed: bool, admin: bool) {
    let fake = Fake::default();
    for module in [Module::IntelMsr, Module::I801, Module::Amd10 { family: 0x15, model: 0 }, Module::Amd17, Module::Piix4] {
        assert!(fake.session(module, installed, admin).unwrap().is_none());
    }
    assert_eq!(fake.state().opens, 0);
}

#[test]
fn driver_not_installed_never_opens() {
    unavailable(false, true);
}

#[test]
fn non_admin_never_opens() {
    unavailable(true, false);
}

fn missing(error: i32) {
    let result = Session::try_open(Module::IntelMsr, None, true, || true, || Err(io::Error::from_raw_os_error(error)));
    assert!(matches!(result, Ok(None)));
}

#[test]
fn missing_driver_file_returns_none() {
    missing(2);
}

#[test]
fn access_denied_returns_none() {
    missing(5);
}

#[test]
fn removed_driver_returns_none() {
    missing(433);
}

#[test]
fn load_error_closes_its_handle() {
    let fake = Fake::default();
    fake.state().load_error = Some(50);
    assert!(matches!(fake.session(Module::I801, true, true), Ok(None)));
    assert_eq!(fake.state().file_drops, 1);
    fake.state().load_error = Some(1117);
    assert!(fake.session(Module::IntelMsr, true, true).is_err());
    assert_eq!(fake.state().file_drops, 2);
}

#[test]
fn stop_during_open_closes_the_file_without_loading_any_module() {
    use nocue_core::{device::Fault, limit::Stop};
    let fake = Fake::default();
    let stop = Stop::new();
    let limit = Limit::new(std::time::Duration::from_secs(10), &stop);
    let attempt = Session::try_open(
        Module::I801,
        Some(&limit),
        true,
        || true,
        || {
            stop.request();
            Ok(Box::new(FakeFile { board: fake.clone(), module: Module::I801, loaded: false }))
        },
    );
    assert!(matches!(attempt, Err(e) if e.fault == Fault::Stopped));
    let state = fake.state();
    assert_eq!((state.loads, state.file_drops), (0, 1));
}

#[test]
fn msr_and_bus_commands_cannot_be_mixed_or_alias_other_registers() {
    let fake = Fake::default();
    let mut bus_session = fake.session(Module::I801, true, true).unwrap().unwrap();
    assert!(bus_session.execute(Command::Read(Msr::PackageStatus)).is_err());
    let mut msr = fake.session(Module::IntelMsr, true, true).unwrap().unwrap();
    let allowed = [Msr::PackageStatus, Msr::TemperatureTarget].map(|r| r as u64);
    assert_eq!(allowed, [0x1B1, 0x1A2]);
    assert!(!allowed.contains(&0x19C));
    assert!(!allowed.contains(&0x1000001B1));
    assert!(msr.execute(Command::Transfer(bus::tests::valid_transfer())).is_err());
    assert!(fake.state().calls.is_empty());
    assert!(fake.state().registers.is_empty());
}

#[test]
fn each_family_can_only_query_its_own_sensor_registers() {
    let fake = Fake::default();
    let mut intel = fake.session(Module::IntelMsr, true, true).unwrap().unwrap();
    let mut zen = fake.session(Module::Amd17, true, true).unwrap().unwrap();
    let mut legacy = fake.session(Module::Amd10 { family: 0x10, model: 0 }, true, true).unwrap().unwrap();
    for register in [Msr::TemperatureTarget, Msr::PackageStatus, Msr::IntelEnergyUnit, Msr::IntelEnergy] {
        assert!(zen.execute(Command::Read(register)).is_err());
        assert!(legacy.execute(Command::Read(register)).is_err());
    }
    for register in [Msr::AmdEnergyUnit, Msr::AmdEnergy] {
        assert!(intel.execute(Command::Read(register)).is_err());
        assert!(legacy.execute(Command::Read(register)).is_err());
    }
    assert!(intel.execute(Command::AmdControlTemperature).is_err());
    assert!(intel.execute(Command::Piix4CurrentPort).is_err());
    assert!(fake.state().registers.is_empty());

    fake.state().unit = Some(14 << 8);
    fake.state().energy = Some(100);
    let mut cpu = Processor::new(intel, None);
    let now = std::time::Instant::now();
    assert_eq!(cpu.watts(now), None);
    fake.state().energy = Some(100 + (53 << 14));
    assert_eq!(cpu.watts(now + std::time::Duration::from_secs(1)), Some(53.0));
    assert_eq!(fake.state().registers, [0x606, 0x611, 0x611]);
}
