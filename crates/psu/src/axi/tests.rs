// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{device::Fault, limit::Stop, option::OptionValue, sensor::SensorKind};
use std::thread;

fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(2))
}

#[derive(Default)]
struct Board {
    started: bool,
    stage: Option<Vec<u8>>,
    triggered: bool,
    terminated: bool,
    stamps: Vec<Instant>,
    product: [u8; 7],
    count: usize,
    closes: usize,
    replace: Option<(usize, Vec<u8>)>,
    stop: Option<Stop>,
}

struct System(Arc<Mutex<Board>>);
struct Port(Arc<Mutex<Board>>, bool);

impl UsbSystem for System {
    fn enumerate(&self) -> DeviceResult<Vec<UsbInfo>> {
        Ok([0x1c00, 0x1c02, 0x1c11, 0x0c13]
            .into_iter()
            .map(|product_id| UsbInfo { path: "private".into(), place: format!("{product_id:04X}@123"), product_id })
            .collect())
    }
    fn open(&self, info: &UsbInfo, limit: &Limit) -> DeviceResult<Box<dyn UsbConnection>> {
        limit.check()?;
        assert!(matches!(info.product_id, 0x1c00 | 0x1c02 | 0x1c11));
        Ok(Box::new(Port(self.0.clone(), info.product_id == 0x1c11)))
    }
}

impl UsbConnection for Port {
    fn exchange(&self, request: &[u8], reply: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        limit.check()?;
        let mut board = self.0.lock().unwrap();
        board.count += 1;
        board.stamps.push(Instant::now());
        let mut response = vec![0xa8];
        let setup = request == [0x54, 0x56, 0x56, 0x59, 0x55, 0x65, 0x69, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0];
        assert_eq!(setup, !board.started, "setup must precede queries and may not be repeated after acknowledgement");
        match request {
            _ if setup => assert!(board.stage.is_none()),
            [0x54, 0x59, 0x56, 0] if self.1 => {
                assert!(board.stage.is_some() && !board.triggered);
                board.triggered = true;
                response.extend([0x55, 0x55]);
            }
            [0x54, 0x5a, 0x56, 0x5a, 0x55, 0x69, 0x55, 0x56, 0x55, 0x6a, 0x55, len, 0x55, low, high, 0] => {
                assert!(board.stage.is_none(), "two register queries interleaved");
                board.stage = Some(match (*len, *low, *high) {
                    (0x6a, 0x99, 0x96) => board.product.to_vec(),
                    (0x59, 0x95, 0x95) => vec![230, 0],
                    (0x59, 0xa6, 0x95) => vec![91, 0xf8],
                    (0x59, 0xa9, 0x95) => vec![30, 0],
                    (0x59, 0x55, 0x96) => vec![0, 0],
                    (0x59, 0xa9, 0xa9) => vec![200, 0x08],
                    (0x59, 0x96, 0x95) if self.1 => vec![2, 0],
                    (0x59, 0x6a, 0x96) if self.1 => vec![220, 8],
                    _ => panic!("forbidden AXi register"),
                });
            }
            [0x54, 0x95, 0x55, 0x6a, 0x55, len, 0x55, 0] => {
                let bytes = board.stage.take().unwrap();
                assert_eq!(board.triggered, self.1);
                board.triggered = false;
                assert_eq!(*len, if bytes.len() == 7 { 0x6a } else { 0x59 });
                for byte in bytes {
                    for nibble in [byte & 15, byte >> 4] {
                        let mut symbol = 0x55;
                        for i in 0..4 {
                            if nibble & (1 << i) != 0 {
                                symbol ^= 3 << (2 * i);
                            }
                        }
                        response.push(symbol);
                    }
                }
            }
            _ => panic!("forbidden AXi operation"),
        }
        if setup || self.1 || board.terminated {
            response.push(0);
        }
        if let Some((n, bytes)) = &board.replace
            && board.count == *n
        {
            response.clone_from(bytes);
        }
        if setup {
            board.started = response == [0xa8, 0];
        }
        if let Some(stop) = &board.stop {
            stop.request();
        }
        reply[..response.len()].copy_from_slice(&response);
        Ok(response.len())
    }
    fn close(&self) {
        let mut board = self.0.lock().unwrap();
        board.started = false;
        board.closes += 1;
    }
}

fn rig(product: [u8; 7]) -> (AxiFamily, Arc<Mutex<Board>>) {
    let board = Arc::new(Mutex::new(Board { product, ..Board::default() }));
    (AxiFamily::new(Arc::new(System(board.clone()))), board)
}

fn open(family: &AxiFamily) -> DeviceResult<Arc<dyn MeterDevice>> {
    let options = Options::from([("fan".into(), OptionValue::Number(20))]);
    family.open("psu-axi:1C00@123", &options, &limit()).map(Option::unwrap)
}

#[test]
fn identify_before_sampling_only_global_registers() {
    for (name, rated) in [(*b"AX760i\0", 760.0), (*b"AX860I ", 860.0), (*b"AX1200i", 1200.0)] {
        let (family, board) = rig(name);
        assert_eq!(family.products(), [0x1c00, 0x1c02, 0x1c11]);
        let found = family.find().unwrap();
        assert_eq!(found.len(), 3);
        assert!(!found[0].is_tested);
        assert_eq!(board.lock().unwrap().count, 0);
        let dev = open(&family).unwrap();
        assert_eq!(dev.options().iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["psu.fanCurve"]);
        assert_eq!(dev.kind(), Some(DeviceKind::PowerSupply));
        assert_eq!(dev.identity().id, found[0].id);
        let list = dev.read(&limit()).unwrap();
        assert_eq!(list.iter().map(|m| m.value).collect::<Vec<_>>(), [230.0, 45.5, 30.0, 0.0, 400.0, 45.5, rated, 40000.0 / rated]);
        assert_eq!(list[3].id, "fan.rpm");
        assert_eq!(list[5].id, "temperature.max");
        assert_eq!(list[5].kind, Temperature);
        assert_eq!((list[6].id.as_str(), list[6].kind), ("power.rated", Power));
        assert_eq!((list[7].id.as_str(), list[7].kind), ("load", SensorKind::Load));
        dev.close();
        assert!(dev.read(&limit()).unwrap_err().is_lost());
        drop(dev);
        let board = board.lock().unwrap();
        assert_eq!(board.count, 13);
        assert_eq!(board.closes, 1);
    }
}

#[test]
fn onboard_serial_bridge_requires_ax1500i_identity() {
    let serial = |family: &AxiFamily| family.open("psu-axi:1C02@123", &Options::new(), &limit());
    let (family, board) = rig(*b"AX1500i");
    let dev = serial(&family).unwrap().unwrap();
    assert_eq!(dev.identity().name, "AX1500i");
    let list = dev.read(&limit()).unwrap();
    assert_eq!(list.len(), 6);
    assert_eq!(list[4].id, "power.native");
    assert_eq!(board.lock().unwrap().count, 13);
    assert!(serial(&rig(*b"AX1200i").0).is_err());
    assert!(serial(&rig(*b"AX1600i").0).is_err());
}

#[test]
fn serial_bridges_accept_one_zero_after_the_ack_and_each_data_record() {
    for (port, name) in
        [("1C00", *b"AX760i\0"), ("1C00", *b"AX860i\0"), ("1C00", *b"AX1200i"), ("1C00", *b"AX1500i"), ("1C02", *b"AX1500i")]
    {
        let (family, board) = rig(name);
        board.lock().unwrap().terminated = true;
        let dev = family.open(&format!("psu-axi:{port}@123"), &Options::new(), &limit()).unwrap().unwrap();
        let list = dev.read(&limit()).unwrap();
        assert_eq!(list[0].value, 230.0);
        let rail_sum = name == *b"AX1500i";
        assert_eq!(list[4].id, if rail_sum { "power.native" } else { "power.out" });
        assert_eq!(list.iter().any(|m| m.id == "load"), !rail_sum);
        assert_eq!(board.lock().unwrap().count, 13);
    }
}

#[test]
fn serial_setup_needs_an_exact_ack_before_identification_and_runs_once_per_open() {
    for (id, name) in [("psu-axi:1C00@123", *b"AX860i\0"), ("psu-axi:1C02@123", *b"AX1500i")] {
        for bad in [vec![], vec![0], vec![0xa8], vec![0xa9, 0], vec![0xa8, 1], vec![0xa8, 0, 0], vec![0xa8, 0x55, 0x55, 0]] {
            let (family, board) = rig(name);
            board.lock().unwrap().replace = Some((1, bad));
            assert_eq!(family.open(id, &Options::new(), &limit()).err().unwrap().fault, Fault::BadReply);
            let board = board.lock().unwrap();
            assert_eq!((board.count, board.closes), (1, 1));
        }
        let (family, board) = rig(name);
        for opens in 1..=2 {
            let dev = family.open(id, &Options::new(), &limit()).unwrap().unwrap();
            dev.close();
            let board = board.lock().unwrap();
            assert_eq!((board.count, board.closes), (3 * opens, opens));
        }
    }
}

#[test]
fn serial_load_preserves_zero_and_peaks_and_needs_a_real_total() {
    for (raw, expected) in [
        ([0x55, 0x55, 0x55, 0x55], Some(0.0)),
        ([0x9a, 0xa6, 0x96, 0x55], Some(125.0)), // 950 W on an AX760i
        ([0xaa, 0xaa, 0xaa, 0xaa], None),
    ] {
        let (family, board) = rig(*b"AX760i\0");
        let dev = open(&family).unwrap();
        let mut reply = vec![0xa8];
        reply.extend(raw);
        board.lock().unwrap().replace = Some((13, reply));
        let list = dev.read(&limit()).unwrap();
        let find = |id| list.iter().find(|m| m.id == id).map(|m| m.value);
        assert_eq!(find("load"), expected);
        assert_eq!(find("power.rated"), expected.map(|_| 760.0));
        assert_eq!(find("temperature.max"), Some(45.5));
        assert_eq!(dev.set_option("psu.fanAction", &OptionValue::Choice("auto".into()), &limit()).unwrap_err().fault, Fault::NotAllowed);
        assert_eq!(board.lock().unwrap().count, 13);
    }
}

#[test]
fn malformed_product_ack_length_or_symbol_ends_the_link() {
    for name in [*b"AX760II", *b"not-axi", [0; 7], [255; 7]] {
        let (family, board) = rig(name);
        assert!(open(&family).is_err());
        assert_eq!(board.lock().unwrap().count, 3);
    }
    for (step, bad) in [
        (4, vec![]),
        (4, vec![0xa9]),
        (4, vec![0xa8, 1]),
        (4, vec![0xa8, 0, 0]),
        (5, vec![0xa8, 0x55, 0x55, 0x55, 0x55, 1]),
        (5, vec![0xa8, 0x55]),
        (5, vec![0xa8, 0xff, 0x55, 0x55, 0x55]),
    ] {
        let (family, board) = rig(*b"AX860i\0");
        let dev = open(&family).unwrap();
        board.lock().unwrap().replace = Some((step, bad));
        assert_eq!(dev.read(&limit()).unwrap_err().fault, Fault::BadReply);
        assert!(dev.read(&limit()).unwrap_err().is_lost());
        assert_eq!(board.lock().unwrap().count, step);
    }
}

#[test]
fn never_turn_bad_voltage_into_zero_and_stop_between_stages() {
    let (family, board) = rig(*b"AX860i\0");
    let dev = open(&family).unwrap();
    board.lock().unwrap().replace = Some((5, vec![0xa8, 0x55, 0x55, 0x55, 0x55]));
    let list = dev.read(&limit()).unwrap();
    assert_eq!(list.len(), 7);
    assert!(list.iter().all(|m| m.kind != Voltage));
    let stop = Stop::new();
    board.lock().unwrap().stop = Some(stop.clone());
    assert_eq!(dev.read(&Limit::new(Duration::from_secs(1), &stop)).unwrap_err().fault, Fault::Stopped);
    assert_eq!(board.lock().unwrap().count, 14);
}

#[test]
fn missing_axi_thermometer_drops_the_combined_reading_without_writing_a_fan_setting() {
    for step in [7, 9] {
        let (family, board) = rig(*b"AX860i\0");
        let dev = open(&family).unwrap();
        dev.set_option(CURVE, &OptionValue::Choice("30:40,60:100".into()), &limit()).unwrap();
        assert_eq!(dev.set_option("fan", &OptionValue::Number(70), &limit()).unwrap_err().fault, Fault::NotAllowed);
        board.lock().unwrap().replace = Some((step, vec![0xa8, 0x55, 0x55, 0x55, 0x55]));
        let list = dev.read(&limit()).unwrap();
        assert_eq!(list.iter().filter(|m| m.kind == Temperature).count(), 1);
        assert!(!list.iter().any(|m| m.id == "temperature.max"));
        assert!(!list.iter().any(|m| m.id.starts_with("fan.curve")));
        assert_eq!(board.lock().unwrap().count, 13);
    }
}

#[test]
fn axi_saved_and_edited_curves_only_preview_and_use_no_extra_exchanges() {
    let (family, board) = rig(*b"AX860i\0");
    let options = Options::from([
        (CURVE.into(), OptionValue::Choice("30:40,60:100".into())),
        ("psu.fanAction".into(), OptionValue::Choice("boost.123".into())),
    ]);
    let dev = family.open("psu-axi:1C00@123", &options, &limit()).unwrap().unwrap();
    for (curve, expected) in [(None, Some(71.0)), (Some("35:50,50:100"), Some(85.0)), (Some(""), None)] {
        if let Some(curve) = curve {
            dev.set_option(CURVE, &OptionValue::Choice(curve.into()), &limit()).unwrap();
        }
        let sample = dev.read(&limit()).unwrap();
        assert_eq!(sample.iter().find(|m| m.id == "fan.curveDuty").map(|m| m.value), expected);
        assert!(!sample.iter().any(|m| m.id == "fan.curveActive"));
        assert_eq!(dev.options().len(), 1);
        assert!(dev.set_option("psu.fanAction", &OptionValue::Choice("boost.123".into()), &limit()).is_err());
    }
    assert!(dev.set_option(CURVE, &OptionValue::Choice("30:90".into()), &limit()).is_err());
    assert_eq!(board.lock().unwrap().count, 33);
    dev.close();
    assert!(dev.set_option(CURVE, &OptionValue::Choice(String::new()), &limit()).unwrap_err().is_lost());
}

#[test]
fn simultaneous_reads_never_mix_up_registers() {
    let (family, _) = rig(*b"AX860i\0");
    let dev = open(&family).unwrap();
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..8 {
                    assert_eq!(dev.read(&limit()).unwrap().len(), 8);
                }
            });
        }
    });
}

fn bulk(family: &AxiFamily) -> DeviceResult<Arc<dyn MeterDevice>> {
    family.open("psu-axi:1C11@123", &Options::new(), &limit()).map(Option::unwrap)
}

#[test]
fn direct_ax1600i_has_a_trigger_terminator_and_native_input_power() {
    let (family, board) = rig(*b"AX1600i");
    let dev = bulk(&family).unwrap();
    assert_eq!(dev.identity().name, "AX1600i");
    let list = dev.read(&limit()).unwrap();
    assert_eq!(list.iter().map(|m| m.value).collect::<Vec<_>>(), [230.0, 45.5, 30.0, 0.0, 2.0, 440.0, 400.0, 45.5]);
    assert_eq!(list[7].id, "temperature.max");
    assert_eq!(list[4].id, "current.in");
    assert_eq!(list[5].id, "power.in");
    assert_eq!(list[6].id, "power.native");
    assert!(!list.iter().any(|m| matches!(m.id.as_str(), "load" | "power.rated" | "power.out")));
    let board = board.lock().unwrap();
    assert_eq!(board.count, 25);
    for (i, pair) in board.stamps.windows(2).enumerate() {
        let gap = if i != 0 && i % 3 == 0 { 100 } else { 5 };
        assert!(pair[1].duration_since(pair[0]) >= Duration::from_millis(gap));
    }
}

#[test]
fn direct_usb_rejects_a_different_product_and_incorrect_acknowledgements() {
    assert!(bulk(&rig(*b"AX1200i").0).is_err());
    assert!(open(&rig(*b"AX1600i").0).is_err());
    for (step, bad) in [
        (1, vec![0xa8]),
        (2, vec![0xa8, 0x55, 0x55, 0]),
        (3, vec![0xa8, 0]),
        (3, vec![0xa8, 0x56, 0x55, 0]),
        (4, vec![0xa8, 0x55, 0x55, 0]),
    ] {
        let (family, board) = rig(*b"AX1600i");
        board.lock().unwrap().replace = Some((step, bad));
        assert_eq!(bulk(&family).err().unwrap().fault, Fault::BadReply);
        assert_eq!(board.lock().unwrap().count, step);
    }
    let (family, board) = rig(*b"AX1600i");
    board.lock().unwrap().replace = Some((1, vec![0]));
    assert!(bulk(&family).is_ok());
    assert_eq!(board.lock().unwrap().count, 5);
}
