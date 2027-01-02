// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::time::Duration;

#[test]
fn transaction_cannot_be_sent_to_another_thread() {
    // If Transaction ever implements Send, both implementations match and inference fails.
    trait Check<T> {
        fn check() {}
    }
    impl<T> Check<()> for T {}
    impl<T: Send> Check<u8> for T {}
    <Transaction<'_> as Check<_>>::check();
}

use crate::pawn::tests::Fake;
use nocue_core::device::Fault;

struct FakeMutex(Fake);

impl BusMutex for FakeMutex {
    fn wait(&self, milliseconds: u32) -> io::Result<Wait> {
        assert!(milliseconds <= 50);
        self.0.state().last_wait = Some(milliseconds);
        let mut state = self.0.state();
        state.waits += 1;
        assert!(!state.held);
        if state.busy || milliseconds < state.busy_for_ms {
            return Ok(Wait::Busy);
        }
        state.held = true;
        Ok(if state.abandoned { Wait::Abandoned } else { Wait::Acquired })
    }

    fn release(&self) {
        let mut state = self.0.state();
        assert!(state.held);
        state.held = false;
        state.releases += 1;
    }
}

impl Drop for FakeMutex {
    fn drop(&mut self) {
        let mut state = self.0.state();
        assert!(!state.held);
        state.mutex_drops += 1;
    }
}

impl Fake {
    pub(crate) fn bus(&self) -> Bus {
        Bus {
            session: self.session(Module::I801, true, true).unwrap().unwrap(),
            mutex: Box::new(FakeMutex(self.clone())),
            closed: Stop::new(),
        }
    }
}

pub(in crate::pawn) fn valid_transfer() -> Transfer {
    Transfer::new(Address::new(0x19).unwrap(), Operation::Signature, &[]).unwrap()
}

fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(10))
}

// Only tests translate arbitrary tuples into operations. The production API takes no register numbers.
fn attempt(bus: &mut Bus, address: u8, register: u8, read: bool, data: &[u8]) -> DeviceResult<Option<u8>> {
    use Operation::*;
    let denied = || DeviceError::not_allowed("No such operation.");
    let addr = Address::new(address).ok_or_else(denied)?;
    let op = [Signature, Model, SelectInfo, StartInfo, InfoByte, Checksum, FirstBlock, LastBlock]
        .into_iter()
        .find(|op| *op as u8 == register && op.is_read() == read)
        .ok_or_else(denied)?;
    bus.acquire(&limit(), 50)?.send(addr, op, data)
}

#[test]
fn every_address_register_and_direction_at_the_driver_boundary() {
    let fake = Fake::default();
    fake.state().override_reply = Some(0);
    let mut bus = fake.bus();
    let mut rgb = [0; 32];
    rgb[0] = 10;
    for address in 0..128 {
        for register in 0..=255 {
            for read in [false, true] {
                let allowed = matches!(address, 0x18..=0x1F | 0x58..=0x5F)
                    && matches!((read, register), (true, 0x40 | 0x42 | 0x43 | 0x44) | (false, 0x21 | 0x61 | 0x31 | 0x32));
                let data: &[u8] = match (read, register) {
                    (true, _) => &[],
                    (false, 0x31) => &rgb,
                    (false, 0x32) => &[0; 6],
                    _ => &[0],
                };
                let before = fake.state().calls.len();
                let result = attempt(&mut bus, address, register, read, data);
                let state = fake.state();
                assert_eq!(result.is_ok(), allowed, "{address:#x} {register:#x} {read}");
                assert_eq!(state.calls.len() - before, usize::from(allowed));
                if allowed {
                    let call = state.calls.last().unwrap();
                    assert_eq!((call.address, call.register, call.read), (address, register, read));
                    assert_eq!(call.protocol, if matches!(register, 0x31 | 0x32) { 5 } else { 2 });
                } else {
                    assert_eq!(result.unwrap_err().fault, Fault::NotAllowed);
                }
            }
        }
    }
    let state = fake.state();
    assert_eq!(state.calls.len(), 128);
    assert_eq!(state.waits, state.releases);
}

#[test]
fn selectors_blocks_and_high_address_bits_cannot_smuggle_other_operations() {
    let fake = Fake::default();
    let mut bus = fake.bus();
    for reg in [0x21, 0x61] {
        for payload in [&[1][..], &[0, 0], &[]] {
            assert!(attempt(&mut bus, 0x19, reg, false, payload).is_err());
        }
    }
    for reg in [0x31, 0x32] {
        for payload in [&[][..], &[0], &[0; 32], &[0; 33]] {
            assert!(attempt(&mut bus, 0x19, reg, false, payload).is_err());
        }
    }
    assert!(attempt(&mut bus, 0x99, 0x61, false, &[0]).is_err());
    assert!(attempt(&mut bus, 0x19, 0x40, true, &[0]).is_err());
    assert!(fake.state().calls.is_empty());
}

#[test]
fn malformed_split_packets_never_send_the_first_block() {
    let fake = Fake::default();
    let mut bus = fake.bus();
    let light = Controller { address: Address(0x19), model: crate::models::MODELS[5], firmware: String::new(), tested: false };
    for count in [0, 6, 10, 12, 255] {
        for len in 0..=42 {
            if matches!((count, len), (6, 20) | (10, 32) | (12, 38)) {
                continue;
            }
            let mut data = [0; 42];
            data[0] = count;
            assert_eq!(bus.colors(&light, &data[..len], &limit()).unwrap_err().fault, Fault::NotAllowed);
        }
    }
    assert!(fake.state().calls.is_empty());
}

#[test]
fn busy_probe_does_not_transfer_or_release_an_unowned_mutex() {
    let fake = Fake::default();
    fake.state().busy = true;
    let result = fake.bus().probe(Address(0x18), Inventory::default(), &limit());
    assert!(matches!(result, Err(e) if e.fault == Fault::Timeout));
    let state = fake.state();
    assert!(state.calls.is_empty());
    assert_eq!((state.waits, state.releases, state.file_drops, state.mutex_drops), (1, 0, 1, 1));
}

#[test]
fn abandoned_mutex_is_released_even_on_io_failure() {
    let fake = Fake::default();
    fake.state().abandoned = true;
    let mut bus = fake.bus();
    assert_eq!(bus.probe(Address(0x19), Inventory::default(), &limit()).unwrap(), None);
    fake.state().before = Some(Box::new(|_| Err(io::Error::from_raw_os_error(1117))));
    assert_eq!(bus.probe(Address(0x19), Inventory::default(), &limit()).unwrap_err().fault, Fault::BadReply);
    let state = fake.state();
    assert!(!state.held);
    assert_eq!(state.releases, 2);
}

#[test]
fn controller_generation_mismatch_and_corrupt_packets_are_rejected_before_bus_access() {
    let fake = Fake::default();
    let mut bus = fake.bus();
    let inventory = Inventory { generation: Some(Generation::Ddr4), ..Inventory::default() };
    assert!(bus.probe(Address(0x19), inventory, &limit()).unwrap().is_none());
    let light = Controller { address: Address(0x59), model: crate::models::MODELS[0], firmware: String::new(), tested: false };
    let mut packet = [0; 32];
    packet[0] = 10;
    assert_eq!(bus.colors(&light, &packet, &limit()).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(fake.state().waits, 0);
    assert!(fake.state().calls.is_empty());
}

#[test]
fn truncated_or_oversize_reply_cannot_become_a_register_byte() {
    let fake = Fake::default();
    let mut bus = fake.bus();
    fake.state().override_reply = Some(0x1C);
    fake.state().reply_size = Some(8);
    assert_eq!(bus.probe(Address(0x19), Inventory::default(), &limit()).unwrap_err().fault, Fault::BadReply);
    fake.state().reply_size = None;
    fake.state().override_reply = Some(0x11C);
    assert_eq!(bus.probe(Address(0x19), Inventory::default(), &limit()).unwrap_err().fault, Fault::BadReply);
    assert!(fake.state().calls.iter().all(|c| c.read));
}

#[test]
fn exhaustive_thermal_allowlist_never_emits_a_write() {
    let fake = Fake::default();
    fake.state().override_reply = Some(0);
    let mut bus = fake.bus();
    let limit = limit();
    for kind in [Generation::Ddr4, Generation::Ddr5] {
        for sensor in Thermometer::all(kind) {
            let mut tx = bus.acquire(&limit, 0).unwrap();
            for op in [Thermal::DeviceId, Thermal::Configuration, Thermal::Temperature] {
                tx.read(sensor, op).unwrap();
            }
        }
    }
    let state = fake.state();
    let sent = state.calls.iter().map(|c| (c.address, c.register, c.read, c.protocol)).collect::<std::collections::HashSet<_>>();
    assert_eq!(sent.len(), 48);
    assert_eq!(state.calls.len(), 48);
    for address in 0..128 {
        for register in 0..=255 {
            for read in [true, false] {
                for protocol in [2, 3, 5] {
                    let expected = read
                        && matches!(
                            (address, register, protocol),
                            (0x18..=0x1F, 0x01 | 0x05 | 0x07, 3) | (0x50..=0x57, 0x00 | 0x31, 3) | (0x50..=0x57, 0x1A, 2)
                        );
                    assert_eq!(sent.contains(&(address, register, read, protocol)), expected);
                }
            }
        }
    }
}

#[test]
fn reserved_bits_and_impossible_temperatures_are_missing() {
    let sensor = Thermometer { generation: Generation::Ddr5, slot: 1 };
    assert_eq!(sensor.decode(0x1FFC), Some(-0.25));
    for bad in [0x0221, 0x0222, 0xE220, 0x0FFF, 0x1000, 0xFFFF] {
        assert!(sensor.decode(bad).is_none());
    }
}

#[test]
fn amd_uses_the_same_transfers_on_the_default_controller_and_only_reads_tctl_under_pci_lock() {
    use crate::pawn::Processor;
    let fake = Fake::default();
    let mut bus = fake.bus();
    bus.session = fake.session(Module::Piix4, true, true).unwrap().unwrap();
    fake.state().override_reply = Some(0);
    assert_eq!(attempt(&mut bus, 0x59, 0x43, true, &[]).unwrap(), Some(0));
    for port in [1, 2, 3, 4, u64::MAX] {
        fake.state().port = port;
        assert_eq!(attempt(&mut bus, 0x59, 0x61, false, &[0]).unwrap_err().fault, Fault::Timeout);
    }
    assert_eq!(fake.state().calls.len(), 1);
    assert!(!fake.state().held);
    fake.state().unit = Some(16 << 8);
    fake.state().energy = Some(65536);
    fake.state().smn = Some(500 << 21);
    let session = fake.session(Module::Amd17, true, true).unwrap().unwrap();
    let mut cpu = Processor::new(session, Some(Box::new(FakeMutex(fake.clone()))));
    fake.state().busy = true;
    assert_eq!(cpu.temperature(), None);
    assert_eq!(fake.state().registers, [0xC0010299]);
    fake.state().busy = false;
    assert_eq!(cpu.temperature(), Some(62.5));
    let start = std::time::Instant::now();
    assert_eq!(cpu.watts(start), None);
    fake.state().energy = Some(2 * 65536);
    assert_eq!(cpu.watts(start + Duration::from_secs(1)), Some(1.0));
    assert_eq!(fake.state().registers, [0xC0010299, 0x59800, 0xC001029B, 0xC001029B]);
    assert_eq!(fake.state().last_wait, Some(0));
    assert!(!fake.state().held);
}

#[test]
fn legacy_amd_uses_only_the_cpu_specific_thermal_register() {
    use crate::pawn::Processor;
    let fake = Fake::default();
    for (family, model, register) in
        [(0x10, 0, 0xA4), (0x15, 0x0E, 0xA4), (0x15, 0x60, 0xD8200CA4), (0x15, 0x7F, 0xD8200CA4), (0x16, 0, 0xA4)]
    {
        fake.state().registers.clear();
        let session = fake.session(Module::Amd10 { family, model }, true, true).unwrap().unwrap();
        let mut cpu = Processor::new(session, Some(Box::new(FakeMutex(fake.clone()))));
        fake.state().smn = Some(400 << 21);
        assert_eq!(cpu.temperature(), Some(50.0));
        fake.state().smn = Some((799 << 21) | (3 << 16));
        let expected = match (family, model) {
            (0x15, 0x60..=0x7F) => None,
            (0x15, 0x0E) => Some(50.5),
            (0x16, _) => Some(50.875),
            _ => Some(99.875),
        };
        assert_eq!(cpu.temperature(), expected);
        assert!(!cpu.measures_power());
        assert_eq!(fake.state().registers, [register, register]);
        assert!(!fake.state().held);
    }
}
