// SPDX-License-Identifier: GPL-3.0-or-later
//! The driver against screens that behave as the references describe them: exact bytes for every model, and what happens when something goes
//! wrong half way.
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult, Family, Fault, Found, LightingDevice, Measured, MeterDevice, ScreenDevice},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::{Limit, Stop},
    option::Options,
    sensor::SensorKind,
};
use nocue_lcd::LcdFamily;

mod edge;
mod nexus;

const CHUNK: usize = 1016;
const ELITE: u16 = 0x0C39;
const LINK: u16 = 0x0C4E;
const XC7: u16 = 0x0C42;

/// Read once more from the references, so that a slip in the driver's table shows up here.
struct Expected {
    product: u16,
    name: &'static str,
    mark: u8,
    firmware: bool,
    /// Percent, and the byte that is sent for it.
    brightness: &'static [(u8, u8)],
    goodbye: &'static [[u8; 2]],
}

const ELITE_STEPS: &[(u8, u8)] = &[(0, 1), (33, 4), (66, 16), (80, 28), (100, 64)];
const LINK_STEPS: &[(u8, u8)] = &[(0, 0), (33, 33), (50, 50), (66, 66), (100, 100)];
const NAUTILUS_STEPS: &[(u8, u8)] = &[(0, 0), (1, 33), (33, 33), (66, 66), (100, 100)];
const ELITE_BYE: &[[u8; 2]] = &[[0x1E, 1], [0x1D, 0], [0x0B, 0x40]];
const LINK_BYE: &[[u8; 2]] = &[[0x1E, 1], [0x1D, 0], [0x0B, 0x64]];

const MODELS: [Expected; 7] = [
    Expected { product: ELITE, name: "Elite LCD screen", mark: 0, firmware: false, brightness: ELITE_STEPS, goodbye: ELITE_BYE },
    Expected { product: 0x0C33, name: "Elite LCD screen", mark: 0, firmware: false, brightness: ELITE_STEPS, goodbye: ELITE_BYE },
    Expected { product: LINK, name: "iCUE LINK LCD screen", mark: 1, firmware: true, brightness: LINK_STEPS, goodbye: LINK_BYE },
    Expected { product: 0x0C43, name: "XD5/XD6 Elite LCD screen", mark: 1, firmware: false, brightness: LINK_STEPS, goodbye: LINK_BYE },
    Expected { product: XC7, name: "XC7 Elite LCD screen", mark: 0, firmware: true, brightness: &[], goodbye: &[[0x1E, 1], [0x1D, 0]] },
    Expected { product: 0x0C55, name: "NAUTILUS LCD screen", mark: 0, firmware: true, brightness: NAUTILUS_STEPS, goodbye: LINK_BYE },
    Expected { product: 0x0C57, name: "NAUTILUS LCD screen", mark: 0, firmware: true, brightness: NAUTILUS_STEPS, goodbye: LINK_BYE },
];

type OnWrite = Box<dyn Fn(usize, &Limit) -> DeviceResult<()> + Send + Sync>;
type OnFeature = Box<dyn Fn(&[u8]) -> DeviceResult<()> + Send + Sync>;
type OnAsk = Box<dyn Fn(&mut [u8]) -> DeviceResult<()> + Send + Sync>;

/// One screen. It keeps everything that it was sent, puts pictures together as a real one does, and is shocked by anything that a real one
/// would store.
#[derive(Default)]
struct Screen {
    inputs: Mutex<std::collections::VecDeque<Vec<u8>>>,
    flushes: AtomicUsize,
    packets: Mutex<Vec<Vec<u8>>>,
    features: Mutex<Vec<Vec<u8>>>,
    asked: Mutex<Vec<u8>>,
    /// What has arrived of the picture that is on its way.
    partial: Mutex<Vec<u8>>,
    shown: Mutex<Vec<Vec<u8>>>,
    times: Mutex<Vec<Duration>>,
    on_write: Mutex<Option<Arc<OnWrite>>>,
    on_feature: Mutex<Option<Arc<OnFeature>>>,
    on_ask: Mutex<Option<Arc<OnAsk>>>,
    users: AtomicUsize,
    overlapped: AtomicBool,
    /// How many handles have been closed.
    closed: AtomicUsize,
}

impl Screen {
    fn on_write(&self, f: impl Fn(usize, &Limit) -> DeviceResult<()> + Send + Sync + 'static) {
        *self.on_write.lock().unwrap() = Some(Arc::new(Box::new(f)));
    }
    fn on_feature(&self, f: impl Fn(&[u8]) -> DeviceResult<()> + Send + Sync + 'static) {
        *self.on_feature.lock().unwrap() = Some(Arc::new(Box::new(f)));
    }
    fn on_ask(&self, f: impl Fn(&mut [u8]) -> DeviceResult<()> + Send + Sync + 'static) {
        *self.on_ask.lock().unwrap() = Some(Arc::new(Box::new(f)));
    }
    fn packets(&self) -> Vec<Vec<u8>> {
        self.packets.lock().unwrap().clone()
    }
    fn commands(&self) -> Vec<[u8; 2]> {
        self.features.lock().unwrap().iter().map(|f| [f[1], f[2]]).collect()
    }
    fn is_untouched(&self) -> bool {
        self.packets().is_empty() && self.commands().is_empty() && self.asked.lock().unwrap().is_empty()
    }
    fn clear(&self) {
        self.packets.lock().unwrap().clear();
        self.features.lock().unwrap().clear();
        self.asked.lock().unwrap().clear();
        self.shown.lock().unwrap().clear();
    }
    fn using(&self, limit: &Limit, action: impl FnOnce() -> DeviceResult<()>) -> DeviceResult<()> {
        limit.check()?;
        if self.users.fetch_add(1, Ordering::SeqCst) != 0 {
            self.overlapped.store(true, Ordering::SeqCst);
        }
        let result = action();
        self.users.fetch_sub(1, Ordering::SeqCst);
        result
    }

    fn take(&self, product: u16, report: &[u8]) {
        match report[..2] {
            [0x02, 0x05] => {
                let mut partial = self.partial.lock().unwrap();
                let (number, length) = (u16::from_le_bytes([report[4], report[5]]), u16::from_le_bytes([report[6], report[7]]));
                if number == 0 {
                    partial.clear();
                }
                assert_eq!(partial.len(), usize::from(number) * CHUNK, "a packet is missing");
                let (data, rest) = report[8..].split_at(length.into());
                assert!(rest.iter().all(|byte| *byte == 0));
                partial.extend(data);
                if report[3] == 1 {
                    self.shown.lock().unwrap().push(std::mem::take(&mut partial));
                }
            }
            [0x02, 0x07] if product == XC7 => assert_eq!(report[2], 31),
            _ => panic!("{:02X?} would be stored, or nobody knows what it does", &report[..8]),
        }
    }
}

struct Connection {
    info: HidInfo,
    screen: Arc<Screen>,
    closed: AtomicBool,
}

impl Connection {
    fn alive(&self) -> DeviceResult<()> {
        if self.closed.load(Ordering::SeqCst) { Err(DeviceError::lost("closed")) } else { Ok(()) }
    }
}

impl HidConnection for Connection {
    fn info(&self) -> &HidInfo {
        &self.info
    }
    fn write(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        assert_eq!(report.len(), self.info.output_len);
        self.alive()?;
        self.screen.using(limit, || {
            self.screen.times.lock().unwrap().push(limit.remaining());
            let hook = self.screen.on_write.lock().unwrap().clone();
            let index = self.screen.packets.lock().unwrap().len();
            if let Some(hook) = hook {
                hook(index, limit)?;
            }
            self.screen.take(self.info.product_id, report);
            self.screen.packets.lock().unwrap().push(report.to_vec());
            Ok(())
        })
    }
    fn set_feature(&self, report: &[u8], limit: &Limit) -> DeviceResult<()> {
        assert_eq!(report.len(), self.info.feature_len);
        assert!(report[0] == 3 && report[3] == 1 && report[4..].iter().all(|byte| *byte == 0));
        if self.info.product_id == 0x1B8E {
            assert!(matches!(&report[1..3], [0x0d, 1] | [0x01, 0x64]), "only the two NEXUS handback reports are allowed");
        } else {
            assert!(matches!(report[1], 0x0B | 0x0C | 0x1D | 0x1E), "{:02X} may be stored in the screen", report[1]);
        }
        assert!(report[1] != 0x0B || self.info.product_id != XC7, "nobody knows whether an XC7 takes a brightness");
        self.alive()?;
        self.screen.using(limit, || {
            let hook = self.screen.on_feature.lock().unwrap().clone();
            if let Some(hook) = hook {
                hook(report)?;
            }
            self.screen.features.lock().unwrap().push(report.to_vec());
            Ok(())
        })
    }
    fn get_feature(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<()> {
        assert_eq!(report.len(), self.info.feature_len);
        self.alive()?;
        self.screen.using(limit, || {
            self.screen.asked.lock().unwrap().push(report[0]);
            let hook = self.screen.on_ask.lock().unwrap().clone();
            match report[0] {
                _ if hook.is_some() => hook.unwrap()(report),
                0x05 => {
                    report[6..14].copy_from_slice(b"0.1.0.21");
                    Ok(())
                }
                0x18 if self.info.product_id == XC7 => {
                    report[2..4].copy_from_slice(&316i16.to_le_bytes());
                    Ok(())
                }
                other => panic!("nobody knows what {other:02X} is"),
            }
        })
    }
    fn read(&self, report: &mut [u8], limit: &Limit) -> DeviceResult<usize> {
        assert_eq!(self.info.product_id, 0x1b8e);
        assert_eq!(report.len(), self.info.input_len);
        loop {
            self.alive()?;
            limit.check()?;
            if let Some(data) = self.screen.inputs.lock().unwrap().pop_front() {
                report[..data.len()].copy_from_slice(&data);
                return Ok(data.len());
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn discard_input(&self) -> DeviceResult<()> {
        assert_eq!(self.info.product_id, 0x1b8e);
        self.alive()?;
        self.screen.inputs.lock().unwrap().clear();
        self.screen.flushes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.screen.closed.fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// What is plugged in. Every connection to the same path is one to the same screen.
#[derive(Default)]
struct Hid {
    devices: Mutex<Vec<HidInfo>>,
    screens: Mutex<Vec<(String, Arc<Screen>)>>,
    opened: AtomicUsize,
}

impl Hid {
    fn with(devices: Vec<HidInfo>) -> Arc<Self> {
        Arc::new(Self { devices: Mutex::new(devices), ..Self::default() })
    }

    fn screen(&self, path: &str) -> Arc<Screen> {
        let mut screens = self.screens.lock().unwrap();
        if let Some((_, screen)) = screens.iter().find(|(p, _)| p == path) {
            return screen.clone();
        }
        screens.push((path.into(), Arc::default()));
        screens[screens.len() - 1].1.clone()
    }
}

impl HidSystem for Hid {
    fn enumerate(&self, vendor_id: u16) -> DeviceResult<Vec<HidInfo>> {
        Ok(self.devices.lock().unwrap().iter().filter(|d| d.vendor_id == vendor_id).cloned().collect())
    }
    fn open(&self, device: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Connection { info: device.clone(), screen: self.screen(&device.path), closed: AtomicBool::new(false) }))
    }
}

/// As Windows describes a 0C39.
fn plugged(product_id: u16, port: u8, serial: Option<&str>) -> HidInfo {
    HidInfo {
        path: format!(r"\\?\hid#vid_1b1c&pid_{product_id:04x}#7&2D8F1E{port}&0&0000#{{4d1e55b2}}"),
        vendor_id: 0x1B1C,
        product_id,
        interface: None,
        usage_page: 0x0C,
        usage: 1,
        input_len: 512,
        output_len: 1024,
        feature_len: 32,
        serial: serial.map(Into::into),
    }
}

fn soon() -> Limit {
    Limit::time_only(Duration::from_secs(30))
}

fn found<T: ?Sized>(family: &dyn Family<T>) -> Vec<String> {
    family.find().unwrap().into_iter().map(|found| found.id).collect()
}

fn open<T: ?Sized>(family: &dyn Family<T>, id: &str) -> DeviceResult<Option<Arc<T>>> {
    family.open(id, &Options::new(), &soon())
}

/// A screen that was just opened, and has forgotten what that took.
fn connect(product: u16) -> (Arc<dyn ScreenDevice>, Arc<Screen>) {
    let info = plugged(product, 1, Some("ABC123"));
    let hid = Hid::with(vec![info.clone()]);
    let family = LcdFamily::new(hid.clone());
    let device = open::<dyn ScreenDevice>(&family, "lcd:ABC123").unwrap().unwrap();
    let screen = hid.screen(&info.path);
    screen.clear();
    (device, screen)
}

/// Bytes that differ from their neighbours, between a real start and end marker.
fn jpeg(length: usize, seed: usize) -> Vec<u8> {
    let mut bytes: Vec<u8> = (0..length).map(|i| (i * 7 + i / 251 + seed) as u8).collect();
    bytes[..2].copy_from_slice(&[0xFF, 0xD8]);
    bytes[length - 2..].copy_from_slice(&[0xFF, 0xD9]);
    bytes
}

fn packets_of(jpeg: &[u8], mark: u8) -> Vec<Vec<u8>> {
    let count = jpeg.len().div_ceil(CHUNK);
    (0..count)
        .map(|i| {
            let data = &jpeg[i * CHUNK..jpeg.len().min((i + 1) * CHUNK)];
            let mut packet = vec![0x02, 0x05, mark, u8::from(i == count - 1), i as u8, 0x00, data.len() as u8, (data.len() >> 8) as u8];
            packet.extend_from_slice(data);
            packet.resize(1024, 0);
            packet
        })
        .collect()
}

fn fault<T>(result: DeviceResult<T>) -> Fault {
    result.err().expect("should have failed").fault
}

#[test]
fn cuts_a_picture_into_exact_packets() {
    let cases = [
        (4, 1),
        (CHUNK - 1, 1),
        (CHUNK, 1),
        (CHUNK + 1, 2),
        (CHUNK * 2, 2),
        (CHUNK * 2 + 1, 3),
        (50_000, 50),
        (CHUNK * 255 + 1, 256),
        (CHUNK * 256, 256),
    ];
    for model in MODELS {
        let (device, screen) = connect(model.product);
        for (length, count) in cases {
            screen.clear();
            let jpeg = jpeg(length, 0);
            device.show_jpeg(&jpeg, &soon()).unwrap();
            assert_eq!(screen.packets().len(), count, "{length}");
            assert!(screen.packets() == packets_of(&jpeg, model.mark), "{:04X}, {length}", model.product);
            assert!(*screen.shown.lock().unwrap() == [jpeg]);
        }
    }
}

#[test]
fn writes_the_documented_bytes() {
    let (device, screen) = connect(ELITE);
    device.show_jpeg(&[0xFF, 0xD8, 0x11, 0x22, 0xFF, 0xD9], &soon()).unwrap();
    let packets = screen.packets();
    assert_eq!(packets.len(), 1);
    assert_eq!(packets[0][..16], [0x02, 0x05, 0x00, 0x01, 0x00, 0x00, 0x06, 0x00, 0xFF, 0xD8, 0x11, 0x22, 0xFF, 0xD9, 0x00, 0x00]);
    assert_eq!(packets[0].len(), 1024);
}

#[test]
fn elite_startup_media_and_storage_options_never_reach_the_device() {
    use nocue_core::option::OptionValue;
    for product in [ELITE, 0x0C33] {
        let (device, screen) = connect(product);
        assert!(device.options().is_empty());
        for id in ["lcd.startup", "lcd.store", "lcd.bootImage", "nexus.page1"] {
            assert_eq!(fault(device.set_option(id, &OptionValue::Switch(true), &soon())), Fault::NotAllowed);
        }
        assert_eq!(fault(device.show_jpeg(b"GIF89a", &soon())), Fault::NotAllowed);
        assert!(screen.is_untouched());
        for frame in 0..3 {
            device.show_jpeg(&jpeg(CHUNK + 1, frame), &soon()).unwrap();
        }
        device.release(&soon()).unwrap();
        assert_eq!(screen.commands(), ELITE_BYE);
        assert!(screen.packets().iter().all(|packet| packet.starts_with(&[0x02, 0x05])));
    }
}

#[test]
fn refuses_what_the_screen_cannot_take() {
    let (device, screen) = connect(ELITE);
    let long = jpeg(CHUNK * 256 + 1, 0);
    let cut = &jpeg(5000, 0)[..4000];
    for bad in [long.as_slice(), cut, b"", b"GIF89a", &[0xFF, 0xD8, 0xFF], &[0xFF, 0xD8, 0xD9]] {
        assert_eq!(fault(device.show_jpeg(bad, &soon())), Fault::NotAllowed);
    }
    assert_eq!(fault(device.set_brightness(101, &soon())), Fault::NotAllowed);
    assert!(screen.is_untouched());
}

#[test]
fn a_stop_half_way_ends_the_picture_and_the_next_one_starts_at_packet_0() {
    let (device, screen) = connect(ELITE);
    let stop = Stop::new();
    let other = stop.clone();
    screen.on_write(move |i, _| {
        if i == 3 {
            other.request();
        }
        Ok(())
    });
    assert_eq!(fault(device.show_jpeg(&jpeg(20_000, 0), &Limit::new(Duration::from_secs(30), &stop))), Fault::Stopped);
    assert_eq!(screen.packets().len(), 4);
    assert!(screen.packets().iter().all(|p| p[3] == 0));

    screen.clear();
    let next = jpeg(3000, 9);
    device.show_jpeg(&next, &soon()).unwrap();
    assert!(screen.packets() == packets_of(&next, 0) && *screen.shown.lock().unwrap() == [next]);
}

#[test]
fn an_ended_limit_sends_nothing() {
    for model in MODELS {
        let info = plugged(model.product, 1, Some("ABC123"));
        let hid = Hid::with(vec![info.clone()]);
        let (family, screen) = (LcdFamily::new(hid.clone()), hid.screen(&info.path));
        let device = open::<dyn ScreenDevice>(&family, "lcd:ABC123").unwrap().unwrap();
        screen.clear();
        let stop = Stop::new();
        stop.request();
        for (limit, expected) in
            [(Limit::new(Duration::from_secs(30), &stop), Fault::Stopped), (Limit::time_only(Duration::ZERO), Fault::Timeout)]
        {
            assert_eq!(fault(device.show_jpeg(&jpeg(3000, 0), &limit)), expected);
            assert_eq!(fault(device.release(&limit)), expected);
            assert_eq!(fault(Family::<dyn ScreenDevice>::open(&family, "lcd:ABC123", &Options::new(), &limit)), expected);
            if model.product != XC7 {
                assert_eq!(fault(device.set_brightness(50, &limit)), expected);
            }
        }
        assert!(screen.is_untouched());
    }
}

#[test]
fn unplugging_half_way_is_reported_once_and_for_all() {
    let (device, screen) = connect(LINK);
    screen.on_write(|i, _| if i == 2 { Err(DeviceError::lost("WriteFile failed on \\\\?\\hid#SERIAL")) } else { Ok(()) });
    let error = device.show_jpeg(&jpeg(20_000, 0), &soon()).unwrap_err();
    assert_eq!(error, DeviceError::lost("The iCUE LINK LCD screen was disconnected."));

    // The handle is dead, so nothing may touch it again.
    screen.on_write(|_, _| panic!("used a dead handle"));
    screen.on_feature(|_| panic!("used a dead handle"));
    assert_eq!(fault(device.show_jpeg(&jpeg(100, 0), &soon())), Fault::ConnectionLost);
    assert_eq!(fault(device.set_brightness(10, &soon())), Fault::ConnectionLost);
    assert_eq!(fault(device.release(&soon())), Fault::ConnectionLost);
    drop(device);
    assert_eq!(screen.closed.load(Ordering::SeqCst), 1);
}

#[test]
fn a_failed_packet_ends_the_picture_but_not_the_connection() {
    let (device, screen) = connect(ELITE);
    let fail = Arc::new(AtomicBool::new(true));
    let failing = fail.clone();
    screen.on_write(move |i, _| if i == 1 && failing.load(Ordering::SeqCst) { Err(DeviceError::timeout("slow")) } else { Ok(()) });
    assert_eq!(fault(device.show_jpeg(&jpeg(20_000, 0), &soon())), Fault::Timeout);
    assert_eq!(screen.packets().len(), 1);
    fail.store(false, Ordering::SeqCst);
    device.show_jpeg(&jpeg(2000, 0), &soon()).unwrap();
    assert_eq!(screen.packets().iter().map(|p| p[4]).collect::<Vec<_>>(), [0, 0, 1]);
}

#[test]
fn a_slow_screen_cannot_hold_a_picture_for_long() {
    let (device, screen) = connect(ELITE);
    screen.on_write(|_, _| {
        thread::sleep(Duration::from_millis(300));
        Ok(())
    });
    let start = Instant::now();
    assert_eq!(fault(device.show_jpeg(&jpeg(100_000, 0), &soon())), Fault::Timeout);
    assert!((1900..10_000).contains(&start.elapsed().as_millis()), "{:?}", start.elapsed());
    assert!(screen.times.lock().unwrap().iter().all(|t| *t <= Duration::from_millis(500)));
}

#[test]
fn every_model_counts_its_brightness_in_its_own_way() {
    for model in MODELS {
        let (device, screen) = connect(model.product);
        for (percent, value) in model.brightness {
            screen.clear();
            device.set_brightness(*percent, &soon()).unwrap();
            let mut report = vec![0x03, 0x0B, *value, 0x01];
            report.resize(32, 0);
            assert_eq!(*screen.features.lock().unwrap(), [report], "{:04X}, {percent}%", model.product);
        }
        screen.clear();
        for percent in 0..=100 {
            device.set_brightness(percent, &soon()).unwrap();
        }
        let values: Vec<u8> = screen.commands().iter().map(|c| c[1]).collect();
        let most = model.brightness.last().map_or(0, |last| last.1);
        assert!(values.is_sorted() && values.iter().all(|value| *value <= most));
        assert_eq!(values.len(), if model.brightness.is_empty() { 0 } else { 101 });
    }
}

#[test]
fn says_goodbye_even_if_one_command_is_refused() {
    for model in MODELS {
        let (device, screen) = connect(model.product);
        device.release(&soon()).unwrap();
        assert_eq!(screen.commands(), model.goodbye, "{:04X}", model.product);

        screen.clear();
        screen.on_feature(|f| if f[1] == 0x1E { Err(DeviceError::bad_reply("refused")) } else { Ok(()) });
        assert_eq!(fault(device.release(&soon())), Fault::BadReply);
        assert_eq!(screen.commands(), model.goodbye[1..]);
        assert_eq!(screen.closed.load(Ordering::SeqCst), 0);
    }
}

/// Also after a picture that broke off, so that the screen does not wait for the rest of it.
#[test]
fn says_goodbye_after_a_failure() {
    let (device, screen) = connect(LINK);
    screen.on_write(|i, _| if i == 4 { Err(DeviceError::timeout("slow")) } else { Ok(()) });
    device.show_jpeg(&jpeg(20_000, 0), &soon()).unwrap_err();
    device.release(&Limit::time_only(Duration::from_millis(500))).unwrap();
    assert_eq!(screen.commands(), LINK_BYE);
}

#[test]
fn opening_asks_for_the_firmware_and_undoes_a_turn_left_by_other_software() {
    let opened = |model: &Expected, prepare: &dyn Fn(&Screen)| {
        let info = plugged(model.product, 1, Some("ABC123"));
        let hid = Hid::with(vec![info.clone()]);
        let screen = hid.screen(&info.path);
        prepare(&screen);
        (open::<dyn ScreenDevice>(&LcdFamily::new(hid), "lcd:ABC123"), screen)
    };
    for model in &MODELS {
        let (device, screen) = opened(model, &|_| {});
        let device = device.unwrap().unwrap();
        let identity = device.identity();
        assert_eq!((identity.id.as_str(), identity.name.as_str()), ("lcd:ABC123", model.name));
        assert_eq!(identity.firmware.as_deref(), model.firmware.then_some("0.1.0.21"), "{:04X}", model.product);
        assert_eq!(identity.is_tested, model.product == ELITE);
        assert_eq!((device.size(), device.max_fps()), ((480, 480), 30));
        assert_eq!(screen.commands(), [[0x0C, 0x00]]);
        assert_eq!(*screen.asked.lock().unwrap(), if model.firmware { vec![0x05] } else { vec![] });
        assert!(screen.packets().is_empty());

        // It may not know any of that. Pictures still work.
        let (device, _) = opened(model, &|screen| {
            screen.on_feature(|_| Err(DeviceError::bad_reply("refused")));
            screen.on_ask(|_| Err(DeviceError::timeout("never answers")));
        });
        assert_eq!(device.unwrap().unwrap().identity().firmware, None);

        let (device, screen) = opened(model, &|screen| screen.on_feature(|_| Err(DeviceError::lost("gone"))));
        assert_eq!(fault(device), Fault::ConnectionLost);
        assert_eq!(screen.closed.load(Ordering::SeqCst), 1);
    }
    // Whatever else is there instead of a version.
    for answer in [b"\0\0\0\0\0\0\0\0", b"\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF", b"C:\\x/y z", b"........"] {
        let (device, _) = opened(&MODELS[2], &|screen| {
            screen.on_ask(|report| {
                report[6..14].copy_from_slice(answer);
                Ok(())
            });
        });
        assert_eq!(device.unwrap().unwrap().identity().firmware, None);
    }
}

#[test]
fn finds_every_screen_and_disturbs_none() {
    let others = [plugged(0x0C32, 9, Some("HUB")), plugged(0x1B8E, 9, Some("NEXUS")), plugged(0x1D0D, 9, Some("EDGE"))];
    let foreign = HidInfo { vendor_id: 0x1234, ..plugged(ELITE, 8, Some("FOREIGN")) };
    let mut devices: Vec<HidInfo> = MODELS.iter().rev().zip(1..).map(|(m, i)| plugged(m.product, i, Some(&format!("S{i}")))).collect();
    devices.extend(others);
    devices.push(foreign);
    let hid = Hid::with(devices);
    let family = LcdFamily::new(hid.clone());
    let screens: &dyn Family<dyn ScreenDevice> = &family;
    assert_eq!(found(screens), ["lcd:S7", "lcd:S6", "lcd:S5", "lcd:S4", "lcd:S3", "lcd:S2", "lcd:S1"]);
    hid.devices.lock().unwrap().reverse();
    assert_eq!(found(screens), ["lcd:S7", "lcd:S6", "lcd:S5", "lcd:S4", "lcd:S3", "lcd:S2", "lcd:S1"]);
    let all = screens.find().unwrap();
    assert_eq!(all[2], Found { id: "lcd:S5".into(), name: "iCUE LINK LCD screen".into(), parent: None, is_tested: false });
    // Only the one that was seen working. `DeviceIdentity` says the same.
    assert_eq!(all.iter().filter(|found| found.is_tested).map(|found| found.id.as_str()).collect::<Vec<_>>(), ["lcd:S7"]);
    assert_eq!(hid.opened.load(Ordering::SeqCst), 0);

    // Several at once, each by itself.
    let (one, two) = (open(screens, "lcd:S7").unwrap().unwrap(), open(screens, "lcd:S5").unwrap().unwrap());
    one.show_jpeg(&jpeg(3000, 1), &soon()).unwrap();
    two.show_jpeg(&jpeg(4000, 2), &soon()).unwrap();
    let shown = |product, port| hid.screen(&plugged(product, port, None).path).shown.lock().unwrap().clone();
    assert!(shown(ELITE, 7) == [jpeg(3000, 1)] && shown(LINK, 5) == [jpeg(4000, 2)]);

    assert!(open(screens, "lcd:S8").unwrap().is_none());
    hid.devices.lock().unwrap().clear();
    assert!(found(screens).is_empty() && open(screens, "lcd:S7").unwrap().is_none());
}

#[test]
fn ids_stay_apart_without_serial_numbers() {
    let ids = |devices: Vec<HidInfo>| found::<dyn ScreenDevice>(&LcdFamily::new(Hid::with(devices)));
    assert_eq!(ids(vec![plugged(ELITE, 1, None)]), ["lcd:0C39"]);
    assert_eq!(ids(vec![plugged(ELITE, 1, Some("  "))]), ["lcd:0C39"]);
    assert_eq!(ids(vec![plugged(ELITE, 1, Some("a/b"))]), ["lcd:0C39"]);
    assert_eq!(ids(vec![plugged(ELITE, 1, Some("a\\b"))]), ["lcd:0C39"]);
    assert_eq!(ids(vec![plugged(ELITE, 1, Some(" A1 "))]), ["lcd:A1"]);
    // Two of a kind go by the port they are on, whichever is listed first.
    let two = ["lcd:0C4E@7&2d8f1e1&0&0000", "lcd:0C4E@7&2d8f1e2&0&0000"];
    assert_eq!(ids(vec![plugged(LINK, 1, None), plugged(LINK, 2, None)]), two);
    assert_eq!(ids(vec![plugged(LINK, 2, None), plugged(LINK, 1, None)]), two);
    let mut bad = plugged(LINK, 3, None);
    bad.path = "bad#path#A\\B\nC".into();
    let fallback = format!("lcd:0C4E@{}", bad.place());
    assert!(ids(vec![bad, plugged(LINK, 2, None)]).contains(&fallback));
    // As cheap devices do it: the same number for everybody, whatever the model.
    let same = ids(vec![plugged(ELITE, 1, Some("0000")), plugged(LINK, 2, Some("0000"))]);
    assert_eq!(same, ["lcd:0000@7&2d8f1e1&0&0000", "lcd:0000@7&2d8f1e2&0&0000"]);
}

#[test]
fn picks_the_entry_that_takes_pictures() {
    let good = HidInfo { interface: Some(0), ..plugged(LINK, 3, Some("S")) };
    let buttons = HidInfo { output_len: 0, feature_len: 0, path: good.path.replace("#7&", "&col02#7&"), ..good.clone() };
    let elsewhere = HidInfo { interface: Some(1), path: good.path.replace("#7&", "&mi_01#7&"), ..good.clone() };
    let hid = Hid::with(vec![elsewhere.clone(), buttons.clone(), good.clone()]);
    let family = LcdFamily::new(hid.clone());
    assert_eq!(found::<dyn ScreenDevice>(&family), ["lcd:S"]);
    open::<dyn ScreenDevice>(&family, "lcd:S").unwrap().unwrap();
    assert_eq!(hid.screen(&good.path).commands(), [[0x0C, 0x00]]);
    assert!(hid.screen(&buttons.path).is_untouched() && hid.screen(&elsewhere.path).is_untouched());

    // Larger reports are filled up with zeros, as Windows wants it.
    let roomy = HidInfo { output_len: 1025, feature_len: 65, ..good.clone() };
    let hid = Hid::with(vec![roomy]);
    let device = open::<dyn ScreenDevice>(&LcdFamily::new(hid.clone()), "lcd:S").unwrap().unwrap();
    device.show_jpeg(&jpeg(3000, 0), &soon()).unwrap();
    assert!(*hid.screen(&good.path).shown.lock().unwrap() == [jpeg(3000, 0)]);

    let refused = |info: HidInfo, id: &str| {
        let hid = Hid::with(vec![info]);
        let family = LcdFamily::new(hid.clone());
        assert_eq!(found::<dyn ScreenDevice>(&family), [id]);
        let error = open::<dyn ScreenDevice>(&family, id).err().unwrap();
        assert_eq!((error.fault, hid.opened.load(Ordering::SeqCst)), (Fault::BadReply, 0));
        error.message
    };
    let blocked = HidInfo { output_len: 0, feature_len: 0, input_len: 0, serial: None, ..good.clone() };
    assert_eq!(
        refused(blocked, "lcd:0C4E"),
        "The iCUE LINK LCD screen is connected but cannot be used. Close other programs that use it, then try again."
    );
    let strange = HidInfo { output_len: 65, ..good };
    assert!(refused(strange, "lcd:S").contains("(reports of 65 and 32 bytes). Please report this."));
}

#[test]
fn threads_take_turns_and_nobody_waits_past_its_limit() {
    let (device, screen) = connect(ELITE);
    screen.on_write(|_, _| {
        thread::sleep(Duration::from_millis(1));
        Ok(())
    });
    let picture = jpeg(10_000, 0);
    thread::scope(|s| {
        for n in 0..4u8 {
            let (device, picture) = (&device, &picture);
            s.spawn(move || {
                for i in 0..5 {
                    if n == 0 { device.set_brightness(i, &soon()) } else { device.show_jpeg(picture, &soon()) }.unwrap();
                }
            });
        }
    });
    let order: Vec<u8> = screen.packets().iter().map(|p| p[4]).collect();
    assert_eq!(order, (0..150).map(|i| i % 10).collect::<Vec<u8>>());
    assert!(!screen.overlapped.load(Ordering::SeqCst));

    // Someone else is in the middle of a slow picture.
    screen.on_write(|_, _| {
        thread::sleep(Duration::from_millis(100));
        Ok(())
    });
    thread::scope(|s| {
        s.spawn(|| device.show_jpeg(&picture, &soon()).unwrap());
        thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        assert_eq!(fault(device.set_brightness(5, &Limit::time_only(Duration::from_millis(100)))), Fault::Timeout);
        assert!(start.elapsed() < Duration::from_millis(400));
    });
}

#[test]
fn closing_ends_a_picture_in_progress() {
    let (device, screen) = connect(ELITE);
    screen.on_write(|_, _| {
        thread::sleep(Duration::from_millis(2));
        Ok(())
    });
    let picture = jpeg(CHUNK * 200, 0);
    thread::scope(|s| {
        let sending = s.spawn(|| device.show_jpeg(&picture, &soon()));
        thread::sleep(Duration::from_millis(40));
        device.close();
        assert_eq!(fault(sending.join().unwrap()), Fault::ConnectionLost);
    });
    assert!(screen.packets().len() < 200);
    assert_eq!(fault(device.set_brightness(5, &soon())), Fault::ConnectionLost);
    device.close();
}

struct Block {
    family: LcdFamily,
    screen: Arc<Screen>,
    lights: Arc<dyn LightingDevice>,
    thermometer: Arc<dyn MeterDevice>,
}

fn block() -> Block {
    let info = plugged(XC7, 1, Some("X"));
    let hid = Hid::with(vec![plugged(ELITE, 2, Some("E")), info.clone()]);
    let family = LcdFamily::new(hid.clone());
    assert_eq!(found::<dyn LightingDevice>(&family), ["lcd:X"]);
    assert_eq!(found::<dyn MeterDevice>(&family), ["lcd:X"]);
    assert!(open::<dyn LightingDevice>(&family, "lcd:E").unwrap().is_none());
    assert!(open::<dyn MeterDevice>(&family, "lcd:E").unwrap().is_none());
    let lights = open::<dyn LightingDevice>(&family, "lcd:X").unwrap().unwrap();
    let thermometer = open::<dyn MeterDevice>(&family, "lcd:X").unwrap().unwrap();
    let screen = hid.screen(&info.path);
    assert!(screen.commands().is_empty() && screen.packets().is_empty() && *screen.asked.lock().unwrap() == [0x05, 0x05]);
    screen.clear();
    Block { family, screen, lights, thermometer }
}

#[test]
fn an_xc7_has_lights() {
    let Block { screen, lights, .. } = block();
    let identity = lights.identity();
    assert_eq!((identity.name.as_str(), identity.firmware.as_deref()), ("XC7 Elite LCD water block", Some("0.1.0.21")));
    assert_eq!((lights.led_count(), lights.zones().len(), lights.zones()[0].count), (31, 1, 31));

    let frame: Vec<Rgb> = (0..31).map(|i| Rgb::new(i, 100 + i, 200 + i)).collect();
    lights.show(&frame, &soon()).unwrap();
    let mut packet = vec![0x02, 0x07, 31];
    packet.extend((0..31).flat_map(|i| [i, 100 + i, 200 + i]));
    packet.resize(1024, 0);
    assert!(screen.packets() == [packet]);

    for wrong in [0, 30, 32] {
        assert_eq!(fault(lights.show(&vec![Rgb::WHITE; wrong], &soon())), Fault::NotAllowed);
    }
    lights.release(&soon()).unwrap();
    assert_eq!((screen.packets().len(), screen.commands().len()), (1, 0));
}

#[test]
fn an_xc7_has_a_thermometer() {
    let Block { screen, thermometer, .. } = block();
    let coolant = |value| Measured { id: "coolant".into(), name: "Coolant".into(), kind: SensorKind::Temperature, value };
    assert_eq!(thermometer.read(&soon()).unwrap(), [coolant(31.6)]);
    for (tenths, expected) in [(10, Some(1.0)), (990, Some(99.0)), (0, None), (9, None), (991, None), (-50, None), (i16::MIN, None)] {
        screen.on_ask(move |report| {
            report[2..4].copy_from_slice(&tenths.to_le_bytes());
            Ok(())
        });
        assert_eq!(thermometer.read(&soon()).unwrap(), Vec::from_iter(expected.map(coolant)), "{tenths}");
    }
    // An answer to another question, none in time, and nobody there any more.
    screen.on_ask(|report| {
        report.fill(0x05);
        Ok(())
    });
    assert_eq!(fault(thermometer.read(&soon())), Fault::BadReply);
    screen.on_ask(|_| Err(DeviceError::timeout("late")));
    assert_eq!(fault(thermometer.read(&soon())), Fault::Timeout);
    screen.on_ask(|_| Err(DeviceError::lost("Windows error 1167")));
    assert_eq!(thermometer.read(&soon()), Err(DeviceError::lost("The XC7 Elite LCD water block was disconnected.")));
    screen.on_ask(|_| panic!("used a dead handle"));
    assert_eq!(fault(thermometer.read(&soon())), Fault::ConnectionLost);
}

/// They have a connection each, and nothing gets between the packets of a picture.
#[test]
fn the_parts_of_an_xc7_take_turns_and_end_by_themselves() {
    let Block { family, screen, lights, thermometer } = block();
    let device = open::<dyn ScreenDevice>(&family, "lcd:X").unwrap().unwrap();
    screen.clear();
    screen.on_write(|_, _| {
        thread::sleep(Duration::from_millis(1));
        Ok(())
    });
    let picture = jpeg(10_000, 0);
    thread::scope(|s| {
        s.spawn(|| (0..8).for_each(|_| device.show_jpeg(&picture, &soon()).unwrap()));
        s.spawn(|| (0..20).for_each(|_| lights.show(&[Rgb::WHITE; 31], &soon()).unwrap()));
        s.spawn(|| (0..20).for_each(|_| assert_eq!(thermometer.read(&soon()).unwrap().len(), 1)));
    });
    assert!(!screen.overlapped.load(Ordering::SeqCst));
    assert_eq!(screen.shown.lock().unwrap().len(), 8); // each in one piece, or the screen would have complained
    assert!(screen.packets().iter().any(|p| p[1] == 7));

    // A frame of the lights does not wait long for a slow picture. The next one is never far.
    screen.on_write(|_, _| {
        thread::sleep(Duration::from_millis(100));
        Ok(())
    });
    screen.clear();
    thread::scope(|s| {
        s.spawn(|| device.show_jpeg(&picture, &soon()).unwrap());
        thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        lights.show(&[Rgb::WHITE; 31], &soon()).unwrap();
        assert!(start.elapsed() < Duration::from_millis(600));
    });
    assert!(screen.packets().iter().all(|p| p[1] == 5));

    // The user turned the screen off. The rest of the block goes on.
    device.release(&soon()).unwrap();
    device.close();
    screen.on_write(|_, _| Ok(()));
    lights.show(&[Rgb::WHITE; 31], &soon()).unwrap();
    assert_eq!(thermometer.read(&soon()).unwrap().len(), 1);
    lights.close();
    assert_eq!(lights.show(&[Rgb::WHITE; 31], &soon()), Err(DeviceError::lost("The XC7 Elite LCD water block was disconnected.")));
    assert_eq!(thermometer.read(&soon()).unwrap().len(), 1);
}
