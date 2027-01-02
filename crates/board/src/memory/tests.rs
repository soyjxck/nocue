// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

#[test]
fn crc8_matches_check_value_and_device_info() {
    assert_eq!(crc8(&[]), 0);
    assert_eq!(crc8(b"123456789"), 0xF4);
    let info = [0x1C, 0x1B, 1, 7, 0, 0, 0, 0, 2, 1, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0];
    assert_eq!(crc8(&info), 5);
}

use crate::pawn::tests::{Dimm, Fake};
use std::io;

fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(10))
}

fn ddr5() -> Inventory {
    Inventory { generation: Some(crate::inventory::Generation::Ddr5), tested_kit: true, ..Inventory::default() }
}

fn scan(bus: Bus, inventory: Inventory, limit: &Limit) -> DeviceResult<Option<Memory>> {
    scan_with_log(bus, inventory, limit, Arc::new(NoLog))
}

fn board(addresses: &[u8]) -> Fake {
    let fake = Fake::default();
    for &address in addresses {
        fake.state().dimms.insert(address, Dimm::new(0x0701));
    }
    fake
}

fn connect(fake: &Fake) -> Memory {
    let device = scan(fake.bus(), ddr5(), &limit()).unwrap().unwrap();
    fake.state().calls.clear();
    device
}

fn failure() -> io::Error {
    io::Error::from_raw_os_error(1117)
}

#[test]
fn empty_sockets_only_receive_the_first_probe() {
    let fake = board(&[]);
    assert!(scan(fake.bus(), ddr5(), &limit()).unwrap().is_none());
    let state = fake.state();
    assert!(state.calls.iter().map(|c| c.address).eq(0x18..=0x1F));
    assert!(state.calls.iter().all(|c| c.read && c.register == 0x43));
    assert_eq!((state.file_drops, state.mutex_drops), (1, 1));
}

#[test]
fn wrong_signatures_stop_before_writes_and_bad_identity_never_enables_color() {
    let fake = board(&[]);
    for address in 0x18..=0x1F {
        let mut dimm = Dimm::new(0x0701);
        match address {
            0x18 => dimm.signature[0] = 0,
            0x19 => dimm.signature[1] = 2,
            0x1A => dimm.corrupt = true,
            0x1B => dimm = Dimm::new(0x0101), // DDR4
            0x1C => dimm = Dimm::new(0x0702),
            0x1D => dimm.info[28] = 3,
            0x1E => dimm.info[0] = 0x34,
            _ => dimm = Dimm::new(0),
        }
        fake.state().dimms.insert(address, dimm);
    }
    assert!(scan(fake.bus(), ddr5(), &limit()).unwrap().is_none());
    let state = fake.state();
    let regs = |a| state.calls.iter().filter(|c| c.address == a).map(|c| c.register).collect::<Vec<_>>();
    assert_eq!(regs(0x18), [0x43]);
    assert_eq!(regs(0x19), [0x43, 0x44]);
    assert!(state.calls.iter().all(|c| c.read || (c.address >= 0x1A && matches!(c.register, 0x61 | 0x21))));
    assert_eq!(state.calls.iter().filter(|c| c.register == 0x42).count(), 8); // Two extra tries for the damaged checksum.
}

#[test]
fn info_is_selected_once_in_order_and_zones_follow_socket_order() {
    let fake = board(&[]);
    let mut later = Dimm::new(0x0701);
    later.signature = [0x1B, 3];
    let mut earlier = Dimm::new(0x0701);
    earlier.signature = [0x1A, 1];
    earlier.info[28] = 5;
    fake.state().dimms.insert(0x1B, later);
    fake.state().dimms.insert(0x19, earlier);
    let device = scan(fake.bus(), ddr5(), &limit()).unwrap().unwrap();
    assert_eq!(device.identity().id, "memory");
    assert_eq!(device.identity().firmware.as_deref(), Some("1.2.9"));
    assert_eq!((device.led_count(), device.max_fps()), (20, 20));
    assert_eq!(
        device.zones(),
        &[
            LedZone {
                id: "dimm1".into(),
                name: "DIMM 1 · Vengeance RGB DDR5".into(),
                places: vec![],
                shape: LedShape::Strip,
                offset: 0,
                count: 10
            },
            LedZone {
                id: "dimm2".into(),
                name: "DIMM 2 · Vengeance RGB DDR5".into(),
                places: vec![],
                shape: LedShape::Strip,
                offset: 10,
                count: 10
            },
        ]
    );
    let state = fake.state();
    for address in [0x19, 0x1B] {
        let mut expected = vec![(true, 0x43), (true, 0x44), (false, 0x61), (false, 0x21)];
        expected.extend([(true, 0x40); 32]);
        expected.push((true, 0x42));
        assert!(state.calls.iter().filter(|c| c.address == address).map(|c| (c.read, c.register)).eq(expected));
    }
    assert_eq!((state.waits, state.releases, state.held), (8, 8, false));
}

#[test]
fn ten_led_packets_match_count_rgb_crc_and_padding_byte_for_byte() {
    let fake = board(&[0x19, 0x1B]);
    let device = connect(&fake);
    let mut frame = [Rgb::BLACK; 20];
    for (i, pixel) in (0u8..10).zip(&mut frame) {
        *pixel = Rgb::new(3 * i + 1, 3 * i + 2, 3 * i + 3);
    }
    device.show(&frame, &limit()).unwrap();
    let state = fake.state();
    assert_eq!(state.calls.len(), 2);
    let first = &state.calls[0];
    assert_eq!((first.address, first.read, first.register, first.protocol), (0x19, false, 0x31, 5));
    assert_eq!(
        first.data,
        [
            32, 10, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 0x7C, 0,
            0, 0, 0, 0, 0, 0,
        ]
    );
    let second = &state.calls[1];
    assert_eq!((second.address, second.read, second.register, second.protocol), (0x1B, false, 0x31, 5));
    let mut black = [0; 40];
    black[..2].copy_from_slice(&[32, 10]);
    black[32] = 0xBB;
    assert_eq!(second.data, black);
}

#[test]
fn six_and_twelve_led_modules_use_exact_lengths_and_dominator_order() {
    let fake = board(&[]);
    fake.state().dimms.insert(0x18, Dimm::new(0x0B01));
    fake.state().dimms.insert(0x1F, Dimm::new(0x0600));
    let device = connect(&fake);
    assert_eq!((device.led_count(), device.zones()[1].offset), (18, 6));
    let mut frame = [Rgb::BLACK; 18];
    for (i, pixel) in (0u8..12).zip(&mut frame[6..]) {
        *pixel = Rgb::new(i, 100 + i, 200 + i);
    }
    device.show(&frame, &limit()).unwrap();
    let state = fake.state();
    assert!(state.calls.iter().map(|c| (c.address, c.register)).eq([(0x18, 0x31), (0x1F, 0x31), (0x1F, 0x32)]));
    let mut short = [0; 40];
    short[..2].copy_from_slice(&[20, 6]);
    short[20] = 0xFA;
    assert_eq!(state.calls[0].data, short);
    assert_eq!(
        state.calls[1].data,
        [
            32, 12, 11, 111, 211, 10, 110, 210, 9, 109, 209, 8, 108, 208, 7, 107, 207, 6, 106, 206, 5, 105, 205, 4, 104, 204, 3, 103, 203,
            2, 102, 202, 1, 0, 0, 0, 0, 0, 0, 0,
        ]
    );
    let mut tail = [0; 40];
    tail[..7].copy_from_slice(&[6, 101, 201, 0, 100, 200, 0xF0]);
    assert_eq!(state.calls[2].data, tail);
    assert_eq!(state.waits, 10); // Eight probes, two complete colour transactions.
}

#[test]
fn duplicate_strips_are_skipped_and_limiter_leaves_a_quarter_slot_for_jitter() {
    let fake = board(&[0x19, 0x1B]);
    let device = connect(&fake);
    let mut frame = [Rgb::BLACK; 20];
    let start = Instant::now();
    let show = |colors: &[Rgb], micros| device.show_at(colors, &limit(), start + Duration::from_micros(micros));
    assert_eq!(show(&frame[1..], 0).unwrap_err().fault, Fault::NotAllowed);
    assert!(fake.state().calls.is_empty());
    show(&frame, 0).unwrap();
    frame[11] = Rgb::WHITE;
    show(&frame, 37_499).unwrap();
    assert_eq!(fake.state().calls.len(), 2);
    show(&frame, 37_500).unwrap();
    assert_eq!(fake.state().calls.len(), 3);
    assert_eq!(fake.state().calls[2].address, 0x1B);
    show(&frame, 100_000).unwrap();
    assert_eq!(fake.state().calls.len(), 3);
    frame[0] = Rgb::WHITE;
    show(&frame, 100_000).unwrap();
    assert_eq!(fake.state().calls.len(), 4);
    assert_eq!(fake.state().calls[3].address, 0x19);
}

#[test]
fn failed_info_transfer_ends_that_probe_and_never_enables_colors() {
    let fake = board(&[0x19, 0x1B]);
    fake.state().before = Some(Box::new(|c| if c.address == 0x19 && c.register == 0x40 { Err(failure()) } else { Ok(()) }));
    let device = scan(fake.bus(), ddr5(), &limit()).unwrap().unwrap();
    assert_eq!(device.led_count(), 10);
    assert_eq!(device.zones()[0].id, "dimm2");
    device.show(&[Rgb::BLACK; 10], &limit()).unwrap();
    let state = fake.state();
    assert_eq!(state.calls.iter().rfind(|c| c.address == 0x19).unwrap().register, 0x40);
    assert!(state.calls.iter().filter(|c| c.register == 0x31).map(|c| c.address).eq([0x1B]));
}

#[test]
fn a_failed_bus_is_different_from_empty_sockets() {
    let fake = board(&[]);
    fake.state().before = Some(Box::new(|_| Err(failure())));
    assert!(matches!(scan(fake.bus(), ddr5(), &limit()), Err(e) if e.fault == Fault::BadReply));
    let state = fake.state();
    assert!(state.calls.iter().all(|c| c.read));
    assert_eq!((state.file_drops, state.mutex_drops), (1, 1));
}

#[test]
fn a_corrupt_identity_recovers_through_a_new_layout_before_its_first_colour() {
    let fake = board(&[0x19, 0x1B]);
    fake.state().dimms.get_mut(&0x19).unwrap().corrupt = true;
    let device = connect(&fake);
    assert_eq!(device.zones()[0].id, "dimm2");
    let start = Instant::now();
    let show = |seconds| device.show_at(&[Rgb::WHITE; 10], &limit(), start + Duration::from_secs(seconds));
    show(0).unwrap();
    show(5).unwrap();
    fake.state().dimms.get_mut(&0x19).unwrap().corrupt = false;
    show(14).unwrap();
    assert!(show(15).unwrap_err().is_lost());
    assert!(!fake.state().calls.iter().any(|c| c.address == 0x19 && c.register == 0x31));
    device.close();
    let reopened = connect(&fake);
    assert!(reopened.zones().iter().map(|z| z.id.as_str()).eq(["dimm1", "dimm2"]));
    reopened.show(&[Rgb::WHITE; 20], &limit()).unwrap();
    assert!(fake.state().calls.iter().map(|c| c.address).eq([0x19, 0x1B]));
}

#[test]
fn conflict_halfway_through_discovery_never_publishes_a_partial_device() {
    for code in [170, 1237] {
        let fake = board(&[0x19, 0x1B]);
        fake.state().before =
            Some(Box::new(move |call| if call.address == 0x1B { Err(io::Error::from_raw_os_error(code)) } else { Ok(()) }));
        assert!(matches!(scan(fake.bus(), ddr5(), &limit()), Err(e) if e.fault == Fault::Timeout));
        fake.state().before = None;
        assert_eq!(connect(&fake).zones().len(), 2);
    }
}

#[test]
fn transient_transfer_errors_do_not_move_a_later_zone() {
    for register in [0x43, 0x44, 0x40, 0x42] {
        let fake = board(&[0x19, 0x1B]);
        let mut failures = 0;
        fake.state().before = Some(Box::new(move |call| {
            if call.address == 0x19 && call.register == register && failures < 2 {
                failures += 1;
                return Err(failure());
            }
            Ok(())
        }));
        let device = connect(&fake);
        assert!(device.zones().iter().map(|z| z.id.as_str()).eq(["dimm1", "dimm2"]));
    }
}

#[test]
fn three_failures_pause_one_dimm_without_word_writes() {
    let fake = board(&[0x19, 0x1B]);
    let device = connect(&fake);
    fake.state().before = Some(Box::new(|c| if c.address == 0x19 { Err(failure()) } else { Ok(()) }));
    let now = Instant::now();
    for i in 0..8u8 {
        let frame = [Rgb::new(0, 0, i); 20];
        device.show_at(&frame, &limit(), now + Duration::from_millis(50 * u64::from(i))).unwrap();
    }
    let state = fake.state();
    assert_eq!(state.calls.iter().filter(|c| c.address == 0x19).count(), 3);
    assert_eq!(state.calls.iter().filter(|c| c.address == 0x1B).count(), 8);
    assert!(state.calls.iter().all(|c| !c.read && c.register == 0x31 && c.protocol == 5));
}

#[test]
fn one_silent_dimm_backs_off_then_resumes_without_interrupting_its_neighbour() {
    #[derive(Default)]
    struct Messages(Mutex<Vec<String>>);
    impl Log for Messages {
        fn event(&self, line: &str) {
            self.0.lock().unwrap().push(line.to_owned());
        }
        fn problem(&self, line: &str) {
            self.event(line);
        }
        fn keep_out(&self, _: &str) {}
        fn recent(&self) -> String {
            self.0.lock().unwrap().join("\n")
        }
        fn finish(&self, _: Duration) {}
    }
    let fake = board(&[0x19, 0x1B]);
    let log = Arc::new(Messages::default());
    let device = scan_with_log(fake.bus(), ddr5(), &limit(), log.clone()).unwrap().unwrap();
    fake.state().calls.clear();
    fake.state().before = Some(Box::new(|c| if c.address == 0x19 { Err(failure()) } else { Ok(()) }));
    let now = Instant::now();
    let show = |ms: u64| {
        let frame = [Rgb::new(0, 0, (ms / 50) as u8); 20];
        device.show_at(&frame, &limit(), now + Duration::from_millis(ms)).unwrap();
    };
    for ms in [0, 50, 100, 5050, 5100, 15050] {
        show(ms);
    }
    assert_eq!(fake.state().calls.iter().filter(|c| c.address == 0x19).count(), 4);
    assert_eq!(log.recent().lines().count(), 1);
    fake.state().before = None;
    show(15100);
    show(15150);
    assert_eq!(fake.state().calls.iter().filter(|c| c.address == 0x19).count(), 6);
    assert_eq!(fake.state().calls.iter().filter(|c| c.address == 0x1B).count(), 8);
    assert_eq!(log.recent().lines().count(), 2);
}

#[test]
fn successful_retry_resets_failure_count_and_all_lost_is_terminal() {
    let fake = board(&[0x19]);
    let device = connect(&fake);
    let mut attempts = 0;
    fake.state().before = Some(Box::new(move |_| {
        attempts += 1;
        if attempts == 3 { Ok(()) } else { Err(failure()) }
    }));
    let now = Instant::now();
    let mut frame = [Rgb::BLACK; 10];
    for i in 0..5 {
        if i == 3 {
            frame[0] = Rgb::WHITE;
        }
        let at = now + Duration::from_millis(i * 50);
        device.show_at(&frame, &limit(), at).unwrap();
        device.show_at(&frame, &limit(), at).unwrap();
    }
    for i in 5..=6 {
        assert!(device.show_at(&frame, &limit(), now + Duration::from_millis(i * 50)).unwrap_err().is_lost());
    }
    assert_eq!(fake.state().calls.len(), 6);
}

fn retry_split_frame(broken: u8) {
    let fake = board(&[]);
    fake.state().dimms.insert(0x19, Dimm::new(0x0801));
    let device = connect(&fake);
    fake.state().before = Some(Box::new(move |c| if c.register == broken { Err(failure()) } else { Ok(()) }));
    let now = Instant::now();
    device.show_at(&[Rgb::BLACK; 12], &limit(), now).unwrap();
    assert_eq!(fake.state().calls.len(), if broken == 0x31 { 1 } else { 2 });
    fake.state().before = None;
    device.show_at(&[Rgb::BLACK; 12], &limit(), now + Duration::from_millis(50)).unwrap();
    assert!(fake.state().calls.iter().rev().take(2).map(|c| c.register).eq([0x32, 0x31]));
}

#[test]
fn failed_first_block_never_sends_tail_and_retries_from_start() {
    retry_split_frame(0x31);
}

#[test]
fn failed_second_block_retries_from_first() {
    retry_split_frame(0x32);
}

#[test]
fn corrupt_and_foreign_neighbors_get_no_color_even_when_one_dimm_passes() {
    let fake = board(&[0x18, 0x19, 0x1A, 0x1C]);
    {
        let mut state = fake.state();
        state.dimms.get_mut(&0x18).unwrap().corrupt = true;
        state.dimms.get_mut(&0x1A).unwrap().info[1] = 0x12;
        state.dimms.insert(0x1B, Dimm::new(0xFFFF));
        state.dimms.get_mut(&0x1C).unwrap().info[28] = 3;
    }
    let device = connect(&fake);
    assert_eq!(device.led_count(), 10);
    assert_eq!(device.zones()[0].id, "dimm2");
    device.show(&[Rgb::BLACK; 10], &limit()).unwrap();
    assert!(fake.state().calls.iter().map(|c| (c.address, c.register)).eq([(0x19, 0x31)]));
}

#[test]
fn cancelled_busy_and_closed_frames_do_not_reach_the_bus() {
    let fake = board(&[0x19]);
    let device = connect(&fake);
    let stop = Stop::new();
    stop.request();
    let frame = [Rgb::BLACK; 10];
    assert_eq!(device.show(&frame, &Limit::new(Duration::from_secs(5), &stop)).unwrap_err().fault, Fault::Stopped);
    let now = Instant::now();
    fake.state().busy = true;
    device.show_at(&frame, &limit(), now).unwrap();
    assert!(fake.state().calls.is_empty());
    fake.state().busy = false;
    device.show_at(&frame, &limit(), now + Duration::from_millis(50)).unwrap();
    device.close();
    device.close();
    assert!(device.show(&frame, &limit()).unwrap_err().is_lost());
    assert!(device.release(&limit()).unwrap_err().is_lost());
    let state = fake.state();
    assert_eq!((state.calls.len(), state.file_drops, state.mutex_drops), (1, 1, 1));
}

#[test]
fn another_program_using_the_bus_does_not_break_a_module() {
    let fake = board(&[0x19]);
    let device = connect(&fake);
    let now = Instant::now();
    fake.state().busy = true;
    for i in 0..20 {
        device.show_at(&[Rgb::BLACK; 10], &limit(), now + Duration::from_millis(50 * i)).unwrap();
    }
    assert!(fake.state().calls.is_empty());
    fake.state().busy = false;
    device.show_at(&[Rgb::BLACK; 10], &limit(), now + Duration::from_secs(1)).unwrap();
    assert_eq!(fake.state().calls.len(), 1);
}

#[test]
fn cancellation_during_info_read_releases_handles_without_further_io() {
    let fake = board(&[0x18]);
    let stop = Stop::new();
    let limit = Limit::new(Duration::from_secs(5), &stop);
    fake.state().before = Some(Box::new(move |c| {
        if c.register == 0x40 {
            stop.request();
        }
        Ok(())
    }));
    assert!(matches!(scan(fake.bus(), ddr5(), &limit), Err(e) if e.fault == Fault::Stopped));
    let state = fake.state();
    assert_eq!((state.calls.len(), state.file_drops, state.mutex_drops, state.held), (5, 1, 1, false));
}

#[test]
fn expired_limits_never_start_a_probe_or_frame() {
    let fake = board(&[0x19]);
    let expired = Limit::time_only(Duration::ZERO);
    assert!(matches!(scan(fake.bus(), ddr5(), &expired), Err(e) if e.fault == Fault::Timeout));
    assert_eq!(fake.state().waits, 0);
    let device = connect(&fake);
    assert_eq!(device.show(&[Rgb::BLACK; 10], &expired).unwrap_err().fault, Fault::Timeout);
    assert!(fake.state().calls.is_empty());
}

#[test]
fn controller_busy_and_lost_arbitration_do_not_retire_a_dimm() {
    let fake = board(&[0x19]);
    let device = connect(&fake);
    let start = Instant::now();
    for i in 0..8 {
        let code = if i % 2 == 0 { 170 } else { 1237 };
        fake.state().before = Some(Box::new(move |_| Err(io::Error::from_raw_os_error(code))));
        device.show_at(&[Rgb::BLACK; 10], &limit(), start + Duration::from_millis(50 * i)).unwrap();
    }
    fake.state().before = None;
    device.show_at(&[Rgb::BLACK; 10], &limit(), start + Duration::from_secs(1)).unwrap();
    assert_eq!(fake.state().calls.len(), 9);
}

#[test]
fn concurrent_close_stops_a_split_frame_before_its_second_block() {
    let fake = board(&[]);
    fake.state().dimms.insert(0x19, Dimm::new(0x0600));
    let device = connect(&fake);
    let closed = device.closed.clone();
    let (started, wait) = std::sync::mpsc::channel();
    fake.state().before = Some(Box::new(move |_| {
        started.send(()).unwrap();
        assert!(closed.wait(Duration::from_secs(5)));
        Ok(())
    }));
    std::thread::scope(|scope| {
        let frame = scope.spawn(|| device.show(&[Rgb::WHITE; 12], &limit()));
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        device.show(&[Rgb::BLACK; 12], &limit()).unwrap(); // Drop a concurrent frame.
        device.close();
        assert!(frame.join().unwrap().unwrap_err().is_lost());
    });
    let state = fake.state();
    assert_eq!((state.calls.len(), state.calls[0].register), (1, 0x31));
    assert_eq!((state.file_drops, state.mutex_drops, state.held), (1, 1, false));
}

#[test]
fn family_discovery_only_looks_at_installation() {
    let absent = MemoryConnector { installed: || false, inventory: || panic!("No need to ask for the kit"), ..MemoryConnector::new() };
    assert!(absent.find().unwrap().is_empty());
    let present = MemoryConnector { installed: || true, inventory: ddr5, ..MemoryConnector::new() };
    for _ in 0..2 {
        assert_eq!(present.find().unwrap(), [Found { id: "memory".into(), name: "Corsair memory".into(), parent: None, is_tested: true }]);
    }
    assert!(present.open("unknown", &Options::new(), &limit()).unwrap().is_none());
    assert!(matches!(present.open("memory", &Options::new(), &Limit::time_only(Duration::ZERO)), Err(e) if e.fault == Fault::Timeout));
}

#[test]
fn every_documented_pid_uses_its_own_address_bank_and_direct_packet() {
    use crate::inventory::Generation::{Ddr4, Ddr5};
    let mut seen = std::collections::HashSet::new();
    for model in crate::models::MODELS {
        for &pid in model.pids {
            assert!(seen.insert(pid));
            let (kind, address) = if pid < 0x600 { (Ddr4, 0x59) } else { (Ddr5, 0x19) };
            let count = match pid >> 8 {
                2 | 6 | 8 => 12,
                4 | 11 => 6,
                _ => 10,
            };
            let fake = board(&[]);
            fake.state().dimms.insert(address, Dimm::new(pid));
            let inventory = Inventory { generation: Some(kind), tested_kit: pid == 0x0701, rt_only: false };
            let device = scan(fake.bus(), inventory, &limit()).unwrap().unwrap();
            assert_eq!(device.led_count(), count);
            assert_eq!(device.identity().is_tested, pid == 0x0701);
            assert!(device.zones()[0].name.contains(model.name));
            let colors = (1..=count).map(|i| Rgb::new(i as u8, 2, 3)).collect::<Vec<_>>();
            device.show(&colors, &limit()).unwrap();
            let state = fake.state();
            assert!(state.calls.iter().all(|c| (c.address & !7) == (address & !7)));
            let blocks: Vec<_> = state.calls.iter().filter(|c| !c.read && c.protocol == 5).collect();
            assert_eq!(blocks.len(), if count == 12 { 2 } else { 1 });
            assert_eq!((blocks[0].register, blocks[0].address, blocks[0].data[1]), (0x31, address, count as u8));
            assert_eq!(blocks[0].data[2], if count == 12 { 12 } else { 1 });
        }
    }
    assert_eq!(seen.len(), 26);
}

#[test]
fn rt_needs_firmware_and_a_matching_corsair_controller() {
    use crate::inventory::Generation::Ddr4;
    let inv = Inventory { generation: Some(Ddr4), rt_only: true, tested_kit: false };
    let fake = board(&[]);
    fake.state().dimms.insert(0x59, Dimm::new(0xE012)); // deliberately unlisted
    assert!(scan(fake.bus(), Inventory { rt_only: false, ..inv }, &limit()).unwrap().is_none());
    let device = scan(fake.bus(), inv, &limit()).unwrap().unwrap();
    assert!(device.zones()[0].name.contains("RGB RT"));
    assert_eq!(device.led_count(), 10);
    assert!(!device.identity().is_tested);
    for mutation in 0..8 {
        let mut dimm = Dimm::new(0xE012);
        match mutation {
            0 => dimm.signature[1] = 7,
            1 => dimm.info[0] = 0,
            2 => dimm.corrupt = true,
            3 => dimm = Dimm::new(0x0701),
            4 => dimm.info[28] = 3,
            5 => dimm = Dimm::new(0xFFFF),
            6 => dimm = Dimm::new(0x0401), // Known six-LED controller conflicts with RT.
            _ => dimm.info[28] = 0xFF,
        }
        fake.state().dimms.insert(0x59, dimm);
        assert!(scan(fake.bus(), inv, &limit()).unwrap().is_none());
    }
    assert!(fake.state().calls.iter().all(|c| c.read || matches!(c.register, 0x61 | 0x21)));
}

#[test]
fn the_tested_flag_requires_the_whole_kit_and_static_frames_refresh_at_two_seconds() {
    let fake = board(&[0x19, 0x1B]);
    let device = connect(&fake);
    assert!(device.identity().is_tested);
    assert!(device.options().is_empty());
    assert_eq!(device.set_option("flash", &nocue_core::option::OptionValue::Switch(true), &limit()).unwrap_err().fault, Fault::NotAllowed);
    let start = Instant::now();
    for ms in [0, 1999, 2000] {
        device.show_at(&[Rgb::BLACK; 20], &limit(), start + Duration::from_millis(ms)).unwrap();
    }
    assert_eq!(fake.state().calls.len(), 4);
    device.release(&limit()).unwrap(); // Direct colours have no documented volatile handback.
    assert_eq!(device.release(&Limit::time_only(Duration::ZERO)).unwrap_err().fault, Fault::Timeout);
    assert_eq!(fake.state().calls.len(), 4);
    let other = scan(fake.bus(), Inventory::default(), &limit()).unwrap().unwrap();
    assert!(!other.identity().is_tested);
    fake.state().dimms.insert(0x1B, Dimm::new(0x0700));
    assert!(!connect(&fake).identity().is_tested);
}
