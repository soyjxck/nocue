// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{device::Fault, limit::Stop};
use std::{
    io::{Read, Write},
    panic::AssertUnwindSafe,
    sync::atomic::AtomicUsize,
    thread,
    time::Instant,
};

use super::*;

fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(4))
}

fn pair(len: usize) -> (File, Arc<Connection>) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = format!(r"\\.\pipe\nocue-cooler-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let server = native::pipe_server(&path).unwrap();
    let info = HidInfo {
        path,
        vendor_id: 0,
        product_id: 0,
        interface: None,
        usage_page: 0,
        usage: 0,
        input_len: len,
        output_len: len,
        feature_len: 32,
        serial: None,
    };
    (server, Arc::new(Connection::open(info, false).unwrap()))
}

fn until_reading(client: &Connection, count: usize) {
    let start = Instant::now();
    while client.file.lock().unwrap().as_ref().is_none_or(|f| Arc::strong_count(f) <= count) {
        assert!(start.elapsed() < Duration::from_secs(2));
        thread::yield_now();
    }
    thread::sleep(Duration::from_millis(10));
}

fn round_trip(size: usize) {
    let (mut server, client) = pair(size);
    let source: Vec<_> = (0..size).map(|n| n as u8).collect();
    let mut read = vec![0; size];
    client.write(&source, &limit()).unwrap();
    server.read_exact(&mut read).unwrap();
    assert_eq!(read, source);
    read.fill(0);
    thread::scope(|scope| {
        let rx = scope.spawn(|| client.read(&mut read, &limit()));
        until_reading(&client, 1);
        server.write_all(&source).unwrap();
        assert_eq!(rx.join().unwrap().unwrap(), size);
    });
    assert_eq!(read, source);
}

#[test]
fn commander_report() {
    round_trip(65);
}
#[test]
fn long_commander_report() {
    round_trip(97);
}
#[test]
fn screen_report() {
    round_trip(1024);
}

#[test]
fn timeouts_drain_before_reuse() {
    let (mut server, client) = pair(65);
    let mut buf = [0; 65];
    for _ in 0..5 {
        assert_eq!(client.read(&mut buf, &Limit::time_only(Duration::from_millis(15))).unwrap_err().fault, Fault::Timeout);
    }
    server.write_all(&[7, 8, 9]).unwrap();
    assert_eq!(client.read(&mut buf, &limit()).unwrap(), 3);
    assert_eq!(&buf[..3], [7, 8, 9]);
}

#[test]
fn stop_drains_before_reuse() {
    let (mut server, client) = pair(65);
    let mut buf = [0; 65];
    let stop = Stop::new();
    thread::scope(|scope| {
        let rx = scope.spawn(|| client.read(&mut buf, &Limit::new(Duration::from_secs(4), &stop)));
        until_reading(&client, 1);
        let start = Instant::now();
        stop.request();
        assert_eq!(rx.join().unwrap().unwrap_err().fault, Fault::Stopped);
        assert!(start.elapsed() < Duration::from_millis(200));
    });
    server.write_all(&[42]).unwrap();
    assert_eq!(client.read(&mut buf, &limit()).unwrap(), 1);
    assert_eq!(buf[0], 42);
}

#[test]
fn cancelling_one_read_leaves_another_alive() {
    let (mut server, client) = pair(65);
    let stop = Stop::new();
    let mut data = [0; 65];
    thread::scope(|scope| {
        let one = scope.spawn(|| client.read(&mut [0; 65], &Limit::new(Duration::from_secs(4), &stop)));
        let two = scope.spawn(|| client.read(&mut data, &limit()));
        until_reading(&client, 2);
        stop.request();
        assert_eq!(one.join().unwrap().unwrap_err().fault, Fault::Stopped);
        server.write_all(&[123]).unwrap();
        assert_eq!(two.join().unwrap().unwrap(), 1);
    });
    assert_eq!(data[0], 123);
}

#[test]
fn full_pipe_times_out_on_write() {
    let (_server, client) = pair(1 << 20);
    let err = client.write(&vec![1; 1 << 20], &Limit::time_only(Duration::from_millis(40))).unwrap_err();
    assert_eq!(err.fault, Fault::Timeout);
}

#[test]
fn close_ends_in_flight_reads_and_rejects_further_calls() {
    let (_server, client) = pair(65);
    let raw = Arc::downgrade(client.file.lock().unwrap().as_ref().unwrap());
    thread::scope(|scope| {
        let one = scope.spawn(|| client.read(&mut [0; 65], &limit()));
        let two = scope.spawn(|| client.read(&mut [0; 65], &limit()));
        until_reading(&client, 2);
        let start = Instant::now();
        client.close();
        client.close();
        assert!(one.join().unwrap().unwrap_err().is_lost());
        assert!(two.join().unwrap().unwrap_err().is_lost());
        assert!(start.elapsed() < Duration::from_secs(1));
    });
    assert!(raw.upgrade().is_none());
    assert!(client.read(&mut [0; 65], &limit()).unwrap_err().is_lost());
    assert!(client.write(&[0; 65], &limit()).unwrap_err().is_lost());
    assert!(client.get_feature(&mut [0; 32], &limit()).unwrap_err().is_lost());
    assert!(client.set_feature(&[0; 32], &limit()).unwrap_err().is_lost());
    assert!(client.discard_input().unwrap_err().is_lost());
    assert_eq!(client.consumer_usages(&[0; 65]), None);
}

#[test]
fn close_ends_pending_write() {
    let (_server, client) = pair(1 << 20);
    thread::scope(|scope| {
        let writer = scope.spawn(|| client.write(&vec![1; 1 << 20], &limit()));
        until_reading(&client, 1);
        client.close();
        assert!(writer.join().unwrap().unwrap_err().is_lost());
    });
}

#[test]
fn dropping_external_reference_keeps_the_read_alive_until_completion() {
    let (mut server, client) = pair(65);
    let weak = Arc::downgrade(&client);
    let in_use = client.clone();
    let rx = thread::spawn(move || {
        let mut data = [0; 65];
        in_use.read(&mut data, &limit()).unwrap();
        data[0]
    });
    until_reading(&client, 1);
    drop(client);
    assert!(weak.upgrade().is_some());
    server.write_all(&[17]).unwrap();
    assert_eq!(rx.join().unwrap(), 17);
    assert!(weak.upgrade().is_none());
}

#[test]
fn panic_unwinds_through_cancel_and_drain() {
    let (mut server, client) = pair(65);
    let mut buf = [0; 65];
    native::PANIC_ON_PENDING.with(|p| p.set(true));
    assert!(std::panic::catch_unwind(AssertUnwindSafe(|| client.read(&mut buf, &limit()))).is_err());
    server.write_all(&[74]).unwrap();
    assert_eq!(client.read(&mut buf, &limit()).unwrap(), 1);
    assert_eq!(buf[0], 74);
}

#[test]
fn disconnected_peer_is_a_lost_handle() {
    let (server, client) = pair(65);
    drop(server);
    assert!(client.read(&mut [0; 65], &limit()).unwrap_err().is_lost());
}

#[test]
fn invalid_lengths_are_rejected_before_issuing_io() {
    let (_server, client) = pair(65);
    assert_eq!(client.write(&[0; 64], &limit()).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(client.read(&mut [0; 64], &limit()).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(client.set_feature(&[0; 31], &limit()).unwrap_err().fault, Fault::NotAllowed);
    assert_eq!(client.get_feature(&mut [0; 33], &limit()).unwrap_err().fault, Fault::NotAllowed);
}

#[test]
fn feature_reports_use_the_callers_stop_and_deadline() {
    let (_server, client) = pair(1024);
    let stop = Stop::new();
    stop.request();
    let stopped = Limit::new(Duration::from_secs(1), &stop);
    let expired = Limit::time_only(Duration::ZERO);
    for (limit, fault) in [(stopped, Fault::Stopped), (expired, Fault::Timeout)] {
        let mut report = [0; 32];
        report[0] = 3;
        assert_eq!(client.get_feature(&mut report, &limit).unwrap_err().fault, fault);
        assert_eq!(client.set_feature(&report, &limit).unwrap_err().fault, fault);
        assert_eq!(report[0], 3);
    }
}

#[test]
fn resets_and_unplugs_mean_connection_lost() {
    for code in [31, 433, 995, 1111, 1117, 1167, 1617] {
        assert!(io_error(code).is_lost());
    }
}

#[test]
fn interface_numbers_are_hex_and_optional() {
    assert_eq!(hex(r"\\?\HID#VID_1B1C&PID_0C32&MI_00#x", "&mi_", 2), Some(0));
    assert_eq!(hex(r"\\?\hid#vid_1b1c&pid_0c32&mi_01&col01#x", "&mi_", 2), Some(1));
    assert_eq!(hex(r"\\?\hid#vid_1b1c&pid_0c39#x", "&mi_", 2), None);
    assert_eq!(hex("dev&mi_Fa", "&mi_", 2), Some(250));
    assert_eq!(hex("dev&mi_€", "&mi_", 2), None);
}

#[test]
fn only_input_only_consumer_controls_use_read_only_access() {
    let (_server, client) = pair(3);
    assert_eq!(client.consumer_usages(&[0; 3]), None);
    let info = HidInfo { usage_page: 12, usage: 1, output_len: 0, feature_len: 0, ..client.info.clone() };
    assert!(consumer_input(&info));
    for other in [
        HidInfo { usage_page: 1, ..info.clone() },
        HidInfo { usage: 2, ..info.clone() },
        HidInfo { input_len: 0, ..info.clone() },
        HidInfo { output_len: 1, ..info.clone() },
        HidInfo { feature_len: 1, ..info },
    ] {
        assert!(!consumer_input(&other));
    }
}

#[test]
fn consumer_input_must_match_the_open_handle_including_any_serial() {
    let (_server, client) = pair(3);
    let info =
        HidInfo { vendor_id: 0x1b1c, product_id: 0x0a06, usage_page: 12, usage: 1, output_len: 0, feature_len: 0, ..client.info.clone() };
    let ids = (0x1b1c, 0x0a06, 0x0100);
    let caps = HIDP_CAPS { UsagePage: 12, Usage: 1, InputReportByteLength: 3, ..Default::default() };
    assert!(same_device(&info, ids, &caps, None));
    assert!(!same_device(&info, (1, 0x0a06, 0), &caps, None));
    assert!(!same_device(&info, (0x1b1c, 0x0a87, 0), &caps, None));
    assert!(!same_device(&info, ids, &caps, Some("new".into())));
    for other in [
        HIDP_CAPS { UsagePage: 1, ..caps },
        HIDP_CAPS { Usage: 2, ..caps },
        HIDP_CAPS { InputReportByteLength: 4, ..caps },
        HIDP_CAPS { OutputReportByteLength: 1, ..caps },
        HIDP_CAPS { FeatureReportByteLength: 1, ..caps },
    ] {
        assert!(!same_device(&info, ids, &other, None));
    }
    let serial = HidInfo { serial: Some("first".into()), ..info };
    assert!(same_device(&serial, ids, &caps, Some("first".into())));
    assert!(!same_device(&serial, ids, &caps, None));
    assert!(!same_device(&serial, ids, &caps, Some("second".into())));
}
