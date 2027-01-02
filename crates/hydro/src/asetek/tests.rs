// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{device::Fault, limit::Stop, option::OptionValue};
use std::{sync::Mutex, time::Duration};

mod control;

fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(2))
}

#[derive(Default)]
struct Board {
    sent: Vec<Vec<u8>>,
    wrong: Option<(usize, usize, u8)>,
    size: Option<usize>,
    short: Option<usize>,
    stop: Option<Stop>,
    pending: Option<Vec<u8>>,
    pause: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
    opens: usize,
    closes: usize,
    cooling: bool,
    h115i_capture: bool,
    pump: u8,
    curves: BTreeMap<u8, Vec<u8>>,
}

struct System(Vec<UsbInfo>, Arc<Mutex<Board>>);
struct Port(u16, Arc<Mutex<Board>>);

impl UsbSystem for System {
    fn enumerate(&self) -> DeviceResult<Vec<UsbInfo>> {
        Ok(self.0.clone())
    }
    fn open(&self, info: &UsbInfo, limit: &Limit) -> DeviceResult<Box<dyn UsbConnection>> {
        limit.check()?;
        assert!(self.0.contains(info));
        self.1.lock().unwrap().opens += 1;
        Ok(Box::new(Port(info.product_id, self.1.clone())))
    }
}

impl UsbConnection for Port {
    fn discard_input(&self, limit: &Limit) -> DeviceResult<()> {
        limit.check()?;
        self.1.lock().unwrap().pending = None;
        Ok(())
    }

    fn exchange(&self, request: &[u8], reply: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        limit.check()?;
        let mut board = self.1.lock().unwrap();
        board.sent.push(request.to_vec());
        if let Some((started, resume)) = board.pause.take() {
            drop(board);
            started.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(5)).unwrap();
            board = self.1.lock().unwrap();
        }
        let n = match (self.0, request) {
            (0x0c02 | 0x0c03 | 0x0c07..=0x0c0a, _) => {
                match request {
                    [0x20, padding @ ..] => assert_eq!(padding, vec![0; if self.0 < 0x0c08 { 31 } else { 0 }]),
                    [0x11, 0, pairs @ ..] if board.cooling => board.curve(0, pairs, 6),
                    [0x13, code @ 0x32..=0x42] if board.cooling => board.pump = *code,
                    _ => panic!("forbidden 690LC operation"),
                }
                reply[..2].copy_from_slice(&1100u16.to_be_bytes());
                reply[8..11].copy_from_slice(&[8, 0, 33]);
                reply[14] = 6;
                reply[23..27].copy_from_slice(&[1, 2, 3, 4]);
                32
            }
            (0x0c12 | 0x0c13 | 0x0c15, _) => {
                // liquidctl issue 536, H115i PRO 1.0.4.0, status capture.
                let captured = board.h115i_capture;
                let data = match request {
                    [0xaa] if captured => vec![1, 0, 4, 0],
                    [0xa9] if captured => vec![33, 1],
                    [0x41, 0] if captured => vec![0, 0, 0x95],
                    [0x41, 1] if captured => vec![1, 0, 0x9e],
                    [0x31] if captured => vec![4, 0x1a],
                    [0xaa] => vec![1, 2, 3, 4],
                    [0xa9] => vec![33, 6, 0],
                    [0x41, fan @ 0..=2] => vec![*fan, 4, 76 + fan],
                    [0x31] => vec![8, 0],
                    [0x33] if board.cooling => vec![board.pump],
                    [0x40, fan, pairs @ ..] if board.cooling => {
                        assert!(*fan < if self.0 == 0x0c12 { 3 } else { 2 });
                        board.curve(*fan, pairs, 7);
                        vec![]
                    }
                    [0x32, mode @ 0..=2] if board.cooling => {
                        board.pump = *mode;
                        vec![]
                    }
                    _ => panic!("forbidden PRO operation"),
                };
                reply[0] = request[0];
                reply[1..3].copy_from_slice(if captured { &[0, 2] } else { &[0x12, 0x34] });
                reply[3..3 + data.len()].copy_from_slice(&data);
                3 + data.len()
            }
            _ => panic!("unrelated product"),
        };
        if let Some((index, at, byte)) = board.wrong
            && index == board.sent.len()
        {
            reply[at] = byte;
        }
        if let Some(stop) = &board.stop {
            stop.request();
        }
        // Bulk input belongs to the controller. Closing the file does not consume it.
        if let Err(e) = limit.check() {
            board.pending = Some(reply[..n].to_vec());
            return Err(e);
        }
        if let Some(old) = board.pending.take() {
            board.pending = Some(reply[..n].to_vec());
            reply[..old.len()].copy_from_slice(&old);
            return Ok(old.len());
        }
        if board.short == Some(board.sent.len()) {
            return Ok(n - 1);
        }
        Ok(board.size.unwrap_or(n))
    }
    fn close(&self) {
        self.1.lock().unwrap().closes += 1;
    }
}

impl Board {
    fn curve(&mut self, index: u8, data: &[u8], points: usize) {
        assert_eq!(data.len(), points * 2);
        let (temps, duties) = data.split_at(points);
        assert!(temps.iter().all(|&t| t <= 60));
        assert!(duties.is_sorted());
        assert_eq!(duties.last(), Some(&100));
        for i in 1..points {
            if temps[i - 1] >= temps[i] {
                assert_eq!((temps[i - 1], temps[i], duties[i - 1]), (60, 60, 100));
            }
        }
        self.curves.insert(index, data.to_vec());
    }
}

fn rig(pids: &[u16]) -> (AsetekFamily, Arc<Mutex<Board>>) {
    let infos =
        pids.iter().map(|&product_id| UsbInfo { product_id, path: "private".into(), place: format!("{product_id:04X}@abcd") }).collect();
    let board = Arc::new(Mutex::new(Board::default()));
    (AsetekFamily::new(Arc::new(System(infos, board.clone()))), board)
}

fn open(family: &AsetekFamily) -> DeviceResult<Arc<dyn MeterDevice>> {
    let found = family.find()?.remove(0);
    let options = Options::from([("pump".into(), OptionValue::Number(60))]);
    family.open(&found.id, &options, &limit()).map(Option::unwrap)
}

#[test]
fn nine_models_report_their_own_channels_without_taking_control() {
    let pids = [0x0c02, 0x0c03, 0x0c07, 0x0c08, 0x0c09, 0x0c0a, 0x0c12, 0x0c13, 0x0c15];
    for pid in pids {
        let (family, board) = rig(&[pid, 0x0c04, 0x0c16, 0x1c00]);
        assert_eq!(family.products(), pids);
        let found = family.find().unwrap();
        assert_eq!(found.len(), 1);
        assert!(!found[0].is_tested);
        assert!(board.lock().unwrap().sent.is_empty());
        let dev = open(&family).unwrap();
        assert_eq!(dev.kind(), Some(DeviceKind::Accessory));
        assert_eq!(dev.identity().firmware.as_deref(), Some("1.2.3.4"));
        assert!(dev.options().is_empty());
        let readings = dev.read(&limit()).unwrap();
        let fans = match pid {
            0x0c12 => 3,
            0x0c13 | 0x0c15 => 2,
            _ => 1,
        };
        assert_eq!(readings.len(), 2 + fans);
        assert_eq!(readings[0].value, 33.6);
        for (i, reading) in readings.iter().enumerate().skip(1).take(fans) {
            assert_eq!(reading.id, format!("fan{i}.rpm"));
            assert_eq!(reading.value, 1099.0 + i as f64);
        }
        assert_eq!(readings.last().unwrap().value, 2048.0);
        dev.close();
        assert!(dev.read(&limit()).unwrap_err().is_lost());
        drop(dev);
        let board = board.lock().unwrap();
        assert_eq!(board.closes, 1);
        assert_eq!(board.sent.len(), if fans == 1 { 2 } else { 3 + fans });
    }
    assert!(rig(&[0x0c09, 0x0c09]).0.find().unwrap().is_empty());
}

#[test]
fn reject_wrong_lengths_headers_channels_and_bad_sensor_values() {
    for (pid, at, wrong) in [
        (0x0c12, 2, (0, 0x41)),
        (0x0c13, 2, (1, 0)),
        (0x0c15, 2, (2, 0)),
        (0x0c12, 3, (3, 1)),
        (0x0c09, 2, (14, 10)),
        (0x0c0a, 2, (10, 255)),
        (0x0c07, 2, (23, 2)),
    ] {
        let (family, board) = rig(&[pid]);
        board.lock().unwrap().wrong = Some((at, wrong.0, wrong.1));
        assert_eq!(open(&family).unwrap().read(&limit()).unwrap_err().fault, Fault::BadReply);
    }
    for pid in [0x0c08, 0x0c15] {
        for n in [0, 4, 8, 31, 65] {
            let (family, board) = rig(&[pid]);
            board.lock().unwrap().size = Some(n);
            assert_eq!(open(&family).err().unwrap().fault, Fault::BadReply);
            assert_eq!(board.lock().unwrap().closes, 1);
        }
    }
    let (family, board) = rig(&[0x0c09]);
    board.lock().unwrap().wrong = Some((2, 8, 0xff));
    let list = open(&family).unwrap().read(&limit()).unwrap();
    assert_eq!(list.len(), 2);
}

#[test]
fn a_stop_during_a_sample_ends_traffic() {
    let (family, board) = rig(&[0x0c12]);
    let dev = open(&family).unwrap();
    let stop = Stop::new();
    board.lock().unwrap().stop = Some(stop.clone());
    assert_eq!(dev.read(&Limit::new(Duration::from_secs(1), &stop)).unwrap_err().fault, Fault::Stopped);
    assert_eq!(board.lock().unwrap().sent.len(), 2);
}

#[test]
fn an_unread_bulk_reply_does_not_poison_the_next_connection() {
    for pid in [0x0c12, 0x0c13, 0x0c15, 0x0c02, 0x0c09] {
        let (family, board) = rig(&[pid]);
        let dev = open(&family).unwrap();
        let stop = Stop::new();
        board.lock().unwrap().stop = Some(stop.clone());
        assert_eq!(dev.read(&Limit::new(Duration::from_secs(1), &stop)).unwrap_err().fault, Fault::Stopped);
        dev.close();
        {
            let mut board = board.lock().unwrap();
            assert!(board.pending.is_some());
            board.stop = None;
        }
        let fresh = open(&family).unwrap();
        assert_eq!(fresh.read(&limit()).unwrap()[0].value, 33.6);
        assert!(board.lock().unwrap().pending.is_none());
    }
}
