// SPDX-License-Identifier: GPL-3.0-or-later
// Simulated device. Packet layout from liquidctl driver/coolit.py and
// docs/developer/protocol/coolit.md, GPL-3.0-or-later.
use super::*;
use nocue_core::{device::Fault, limit::Stop, option::OptionValue};
use std::{
    sync::{Mutex, atomic::AtomicUsize},
    thread,
};

fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(3))
}

struct Fake {
    model: u8,
    count: u8,
    temperature: [u8; 2],
    pending: Option<[u8; 65]>,
    sent: Vec<[u8; 5]>,
    corrupt: Option<(usize, u8)>,
    length: usize,
    closes: usize,
    stop: Option<Stop>,
    silent: Option<std::sync::mpsc::Sender<Duration>>,
}

struct System {
    devices: Vec<HidInfo>,
    board: Arc<Mutex<Fake>>,
}

impl HidSystem for System {
    fn enumerate(&self, vid: u16) -> DeviceResult<Vec<HidInfo>> {
        assert_eq!(vid, 0x1b1c);
        Ok(self.devices.clone())
    }

    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        assert!(self.devices.contains(info));
        Ok(Box::new(Handle { info: info.clone(), board: self.board.clone() }))
    }
}

struct Handle {
    info: HidInfo,
    board: Arc<Mutex<Fake>>,
}

impl HidConnection for Handle {
    fn info(&self) -> &HidInfo {
        &self.info
    }

    fn discard_input(&self) -> DeviceResult<()> {
        assert!(self.board.lock().unwrap().pending.is_none(), "another query is still waiting");
        Ok(())
    }

    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        limit.check()?;
        let mut board = self.board.lock().unwrap();
        assert_eq!(report.len(), 65);
        assert_eq!(&report[5..], &[0; 60]);
        assert_eq!(&report[..2], &[0, 3]);
        let seq = report[2];
        assert!((1..=31).contains(&seq));
        let bytes = match (report[3], report[4]) {
            (7, 0) => [board.model, 0],
            (7, 0x0d) => [board.count, 0],
            (9, 1) => [0, 0x20],
            (9, 0x0e) => board.temperature,
            _ => panic!("forbidden operation on CoolIT"),
        };
        board.sent.push(report[..5].try_into().unwrap());
        let mut reply = [0; 65];
        reply[..5].copy_from_slice(&[0, seq, report[3], bytes[0], bytes[1]]);
        if let Some((at, wrong)) = board.corrupt {
            reply[at] = wrong;
        }
        assert!(board.pending.replace(reply).is_none());
        if let Some(stop) = &board.stop {
            stop.request();
        }
        Ok(())
    }

    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        limit.check()?;
        let mut board = self.board.lock().unwrap();
        report.copy_from_slice(&board.pending.take().unwrap());
        if let Some(ready) = board.silent.take() {
            drop(board);
            ready.send(limit.remaining()).unwrap();
            thread::sleep(limit.remaining());
            return Err(DeviceError::timeout("No meter reply."));
        }
        Ok(board.length)
    }

    fn close(&self) {
        self.board.lock().unwrap().closes += 1;
    }

    fn get_feature(&self, _: &mut [u8], _: &Limit) -> DeviceResult<()> {
        panic!("unexpected feature report")
    }
    fn set_feature(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        panic!("unexpected feature report")
    }
}

fn info() -> HidInfo {
    HidInfo {
        vendor_id: 0x1b1c,
        product_id: 0x0c04,
        path: "private-usb-path".into(),
        serial: Some("S1".into()),
        interface: None,
        usage_page: 0xff00,
        usage: 1,
        input_len: 65,
        output_len: 65,
        feature_len: 0,
    }
}

fn rig(devices: Vec<HidInfo>) -> (CoolitFamily, Arc<Mutex<Fake>>) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!(r"Local\noCUE-CoolIT-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let board = Arc::new(Mutex::new(Fake {
        model: 0x42,
        count: 1,
        temperature: [85, 34],
        pending: None,
        sent: Vec::new(),
        corrupt: None,
        length: 65,
        closes: 0,
        stop: None,
        silent: None,
    }));
    let hid = Arc::new(System { devices, board: board.clone() });
    (CoolitFamily { hid, mutex: Arc::new(SharedMutex::new(&name)) }, board)
}

fn open(family: &CoolitFamily) -> DeviceResult<Arc<dyn MeterDevice>> {
    let options = Options::from([("pump".into(), OptionValue::Number(50))]);
    family.open("coolit:S1", &options, &limit()).map(Option::unwrap)
}

#[test]
fn discovery_is_silent_and_unambiguous() {
    let (family, board) = rig(vec![
        HidInfo { input_len: 64, serial: None, ..info() },
        HidInfo { output_len: 0, serial: None, ..info() },
        HidInfo { interface: Some(1), serial: None, ..info() },
        HidInfo { product_id: 0x0c05, serial: None, ..info() },
        HidInfo { vendor_id: 1, serial: None, ..info() },
        HidInfo { usage_page: 1, serial: None, ..info() },
        HidInfo { usage: 2, serial: None, ..info() },
        HidInfo { feature_len: 65, serial: None, ..info() },
        info(),
        HidInfo { path: "also-private".into(), ..info() },
        HidInfo { path: "third-port".into(), serial: Some("unsafe/name".into()), ..info() },
    ]);
    let found = family.find().unwrap();
    assert_eq!(family.products(), [0x0c04]);
    assert_eq!(found.len(), 1);
    assert!(found[0].id.starts_with("coolit:0C04@"));
    assert!(!found[0].id.contains("third-port"));
    assert!(!found[0].is_tested);
    assert!(family.open("coolit:S1", &Options::new(), &limit()).unwrap().is_none());
    assert!(board.lock().unwrap().sent.is_empty());
}

#[test]
fn only_read_commands_for_identified_single_sensor_coolers() {
    for (model, name) in [(0x3b, "H80i"), (0x3c, "H100i"), (0x40, "H100i GT"), (0x41, "H110i GT"), (0x42, "H110i")] {
        let (family, board) = rig(vec![info()]);
        board.lock().unwrap().model = model;
        let meter = open(&family).unwrap();
        assert_eq!(meter.identity().id, family.find().unwrap()[0].id);
        assert_eq!(meter.identity().name, format!("Hydro {name} (monitor only)"));
        assert_eq!(meter.identity().firmware.as_deref(), Some("2.0.0"));
        assert_eq!(meter.kind(), Some(DeviceKind::Accessory));
        assert!(meter.options().is_empty());
        assert_eq!(meter.set_option("pump", &OptionValue::Number(50), &limit()).unwrap_err().fault, Fault::NotAllowed);
        let readings = meter.read(&limit()).unwrap();
        assert_eq!(readings.len(), 1);
        assert_eq!(readings[0].id, "coolant");
        assert_eq!(readings[0].kind, SensorKind::Temperature);
        assert!((readings[0].value - 34.333333).abs() < 0.000001);
        meter.close();
        assert!(meter.read(&limit()).unwrap_err().is_lost());
        drop(meter);
        let board = board.lock().unwrap();
        assert_eq!(board.closes, 1);
        assert_eq!(board.sent, [[0, 3, 2, 7, 0], [0, 3, 3, 7, 13], [0, 3, 4, 9, 1], [0, 3, 5, 9, 14]]);
    }
}

#[test]
fn reject_other_bridges_and_ambiguous_sensors() {
    for (model, count, requests) in [(0, 1, 1), (0x39, 1, 1), (0x3d, 4, 1), (255, 1, 1), (0x42, 0, 2), (0x41, 2, 2)] {
        let (family, board) = rig(vec![info()]);
        board.lock().unwrap().model = model;
        board.lock().unwrap().count = count;
        assert!(open(&family).is_err());
        let board = board.lock().unwrap();
        assert_eq!(board.sent.len(), requests);
        assert_eq!(board.closes, 1);
    }
}

#[test]
fn no_measurement_from_bad_reports_or_missing_thermistors() {
    let (family, board) = rig(vec![info()]);
    let meter = open(&family).unwrap();
    for invalid in [[0, 0], [0, 0xb4], [255, 255], [1, 100]] {
        board.lock().unwrap().temperature = invalid;
        assert!(meter.read(&limit()).unwrap().is_empty());
    }
    for (length, corrupt) in [(64, None), (0, None), (66, None), (65, Some((0, 1))), (65, Some((1, 0))), (65, Some((2, 7)))] {
        board.lock().unwrap().length = length;
        board.lock().unwrap().corrupt = corrupt;
        assert_eq!(meter.read(&limit()).unwrap_err().fault, Fault::BadReply);
    }
}

#[test]
fn cancellation_after_the_model_query_closes_without_further_traffic() {
    let (family, board) = rig(vec![info()]);
    let stop = Stop::new();
    board.lock().unwrap().stop = Some(stop.clone());
    let err = family.open("coolit:S1", &Options::new(), &Limit::new(Duration::from_secs(2), &stop)).err().unwrap();
    assert_eq!(err.fault, Fault::Stopped);
    let board = board.lock().unwrap();
    assert_eq!(board.sent.len(), 1);
    assert_eq!(board.closes, 1);
}

#[test]
fn a_silent_meter_gives_the_shared_mutex_back_before_hydro_times_out() {
    let hydro = crate::tests::fake::Rig::new(0x0c18);
    let dev = hydro.open().unwrap();
    let (mut family, board) = rig(vec![info()]);
    family.mutex = Arc::new(SharedMutex::new(&hydro.guard));
    let meter = open(&family).unwrap();
    for opening in [false, true] {
        let (ready, started) = std::sync::mpsc::channel();
        board.lock().unwrap().silent = Some(ready);
        thread::scope(|scope| {
            let silent = scope.spawn(|| {
                let error = if opening { open(&family).err().unwrap() } else { meter.read(&limit()).unwrap_err() };
                assert_eq!(error.fault, Fault::Timeout);
            });
            let budget = started.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(budget <= Duration::from_millis(150));
            assert!(dev.read(&limit()).unwrap().coolant.is_some());
            silent.join().unwrap();
        });
    }
    assert_eq!(hydro.opens(), 1);
}

#[test]
fn simultaneous_reads_share_the_counter_and_wrap_without_zero() {
    let (family, board) = rig(vec![info()]);
    let meter = open(&family).unwrap();
    thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                for _ in 0..35 {
                    assert_eq!(meter.read(&limit()).unwrap().len(), 1);
                }
            });
        }
    });
    let board = board.lock().unwrap();
    assert_eq!(board.sent.len(), 73);
    for (i, packet) in board.sent.iter().enumerate() {
        assert_eq!(usize::from(packet[2]), (i + 1) % 31 + 1);
    }
}
