// SPDX-License-Identifier: GPL-3.0-or-later
//! Simulated mice, keyboards and mats, made from the rows of the tables.
use std::{
    sync::{
        Arc, MutexGuard,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nocue_core::{
    color::Rgb,
    device::{Family, Found, LightingDevice, MeterDevice},
    hid::HidInfo,
    key::KeyDevice,
    limit::Limit,
    option::{OptionValue, Options},
};
use nocue_fakes::{Bragi, Format, Plug, Target, World, info};

use crate::{
    Pace, PeripheralFamily,
    model::{Level, Model, Setting, Speech},
};

/// Long enough for a busy PC, and short enough to wait for.
pub const QUICK: Pace = Pace {
    hands: Duration::from_millis(250),
    ping: Duration::from_millis(100),
    radio: Duration::from_millis(40),
    roster: Duration::from_secs(60),
    battery: Duration::from_millis(40),
    repeat: Duration::from_millis(200),
    flash: Duration::from_millis(100),
    settle: Duration::from_millis(30),
    patience: Duration::from_secs(60),
    restore: Duration::from_secs(600),
};
/// Everything rare stays away, so that the commands can be counted.
pub const CALM: Pace = Pace {
    hands: Duration::from_millis(400),
    ping: Duration::from_secs(600),
    radio: Duration::from_secs(600),
    battery: Duration::from_secs(600),
    repeat: Duration::from_secs(600),
    ..QUICK
};

pub fn soon() -> Limit {
    Limit::time_only(Duration::from_secs(3))
}

/// Waits for something that another thread does.
pub fn eventually(what: &str, is_so: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !is_so() {
        assert!(Instant::now() < end, "never: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

/// One device, with the two collections that matter.
pub struct Toy {
    pub model: &'static Model,
    pub main: Plug<Bragi>,
    pub events: Plug<Bragi>,
}

pub fn format(model: &Model) -> Format {
    if model.speech == Speech::First { Format::V1 } else { Format::Session }
}

pub fn infos(product: u16, serial: &str) -> [HidInfo; 2] {
    infos_of(product, serial, 65)
}

/// `len`: the size of a report. Some keyboards have larger ones than everybody else.
pub fn infos_of(product: u16, serial: &str, len: usize) -> [HidInfo; 2] {
    let main = HidInfo { interface: Some(1), ..info(product, serial, len) };
    let events = HidInfo { path: format!("{}-events", main.path), interface: Some(2), usage: 2, output_len: 0, ..main.clone() };
    [main, events]
}

impl Toy {
    pub fn plug(world: &World, model: &'static Model) -> Self {
        Self::plug_with(world, model, "ABC123", |_| {})
    }

    pub fn plug_with(world: &World, model: &'static Model, serial: &str, change: impl FnOnce(&mut Target)) -> Self {
        Self::plug_sized(world, model, infos(model.products[0], serial), change)
    }

    pub fn plug_sized(world: &World, model: &'static Model, [main, events]: [HidInfo; 2], change: impl FnOnce(&mut Target)) -> Self {
        let len = main.input_len;
        let mut firmware = Bragi::new(format(model), len);
        fill(firmware.main(), model);
        change(firmware.main());
        Self { model, main: world.plug(main, firmware), events: world.plug(events, Bragi::new(format(model), len)) }
    }

    pub fn firmware(&self) -> MutexGuard<'_, Bragi> {
        self.main.firmware.lock().unwrap()
    }

    pub fn mode(&self) -> u8 {
        self.firmware().main().mode
    }

    pub fn property(&self, id: u16) -> Vec<u8> {
        self.firmware().main().properties[&id].clone()
    }

    pub fn kept_writes(&self) -> usize {
        self.firmware().main().kept_writes
    }

    /// The last thing that was written to this file.
    pub fn file(&self, id: u16) -> Option<Vec<u8>> {
        self.firmware().main().writes.iter().rfind(|(file, _)| *file == id).map(|(_, data)| data.clone())
    }

    /// The colours that it shows, in its own order.
    pub fn colors(&self) -> Vec<Rgb> {
        let writes = self.firmware().main().writes.clone();
        colors(self.model, &writes)
    }

    /// Both collections of it, as if somebody had pulled the plug.
    pub fn unplug(&self) {
        self.main.unplug();
        self.events.unplug();
    }

    pub fn is_let_go(&self) -> bool {
        self.main.open_count() + self.events.open_count() == 0
    }

    /// These keys are down now, by their numbers, and no others.
    pub fn press(&self, numbers: &[u8]) {
        self.say(2, &bitmap(numbers));
    }

    pub fn turn(&self, steps: i8) {
        self.say(5, &[0, 0, steps.cast_unsigned()]);
    }

    pub fn say(&self, kind: u8, data: &[u8]) {
        self.events.inject(event(format(self.model), 0, kind, data));
    }
}

pub fn bitmap(numbers: &[u8]) -> Vec<u8> {
    let mut bits = vec![0; 20];
    for number in numbers {
        bits[usize::from(number / 8)] |= 1 << (number % 8);
    }
    bits
}

pub fn event(format: Format, from: u8, kind: u8, data: &[u8]) -> Vec<u8> {
    let head = if format == Format::V1 { vec![0, from, kind] } else { vec![0, from, 1, 2, kind] };
    let mut report = [&head[..], data].concat();
    report.resize(65, 0);
    report
}

/// The last picture among everything that was written to a device.
pub fn colors(model: &Model, writes: &[(u16, Vec<u8>)]) -> Vec<Rgb> {
    let is_planes = model.paint.file == nocue_bragi::File::PLANES;
    let id = if is_planes || model.name == "M55" { 1 } else { 0x22 };
    let (_, data) = writes.iter().rfind(|(file, _)| *file == id).unwrap_or_else(|| panic!("{} shows nothing", model.name));
    let count = usize::from(model.paint.lights);
    if is_planes {
        assert_eq!(data.len(), 3 * count + usize::from(model.paint.spare), "{}", model.name);
        return (0..count).map(|n| Rgb::new(data[n], data[count + n], data[2 * count + n])).collect();
    }
    assert_eq!((data.len(), &data[..2]), (3 * count + 2, &[0x12, 0][..]), "{}", model.name);
    data[2..].chunks(3).map(|color| Rgb::new(color[0], color[1], color[2])).collect()
}

/// As it comes out of the box, with everything that its row says it has.
pub fn fill(target: &mut Target, model: &Model) {
    let mut set = |id: u16, value: &[u8]| _ = target.properties.insert(id, value.to_vec());
    set(0x0F, &750u16.to_le_bytes());
    set(0x10, &[2]);
    if model.keyboard().is_some() {
        set(0x41, &[1]);
    }
    if let Some(mouse) = model.mouse() {
        for register in mouse.dpi.registers {
            set((*register).into(), &900u16.to_le_bytes());
        }
    }
    for setting in model.settings {
        match setting {
            Setting::PollingRate(codes) => set(0x01, &codes[..1]),
            Setting::LiftHeight(codes) => set(0x06, &codes[..1]),
            Setting::AngleSnapping => set(0x07, &[0]),
            Setting::ButtonResponse => set(0xB0, &[0]),
            Setting::LeftHand => set(0x52, &[0]),
            Setting::SleepTime => {
                set(0x0D, &[1]);
                set(0x0E, &900_000u32.to_le_bytes());
            }
            Setting::Surface => set(0x3C, &[0]),
            Setting::MotionSync => set(0x0113, &[0]),
            Setting::RippleControl => set(0x0114, &[0]),
            Setting::Brightness(Level::Thousandths) => set(0x02, &1000u16.to_le_bytes()),
            Setting::Brightness(Level::Steps(most)) => set(0x44, &[*most]),
            Setting::AutoBrightness => {
                set(0xC4, &[0]);
                set(0xC5, &[0]);
            }
            Setting::WindowsLock => {
                set(0x45, &[0]);
                set(0x4A, &[1]);
            }
            Setting::FlashTap => {
                set(0xFB, &[0]);
                set(0xFC, &[0]);
            }
        }
    }
    target.rgb_file_01 = model.name == "M55";
}

pub fn family(world: &World, pace: Pace) -> Arc<PeripheralFamily> {
    Arc::new(PeripheralFamily::with_pace(Arc::new(world.clone()), pace))
}

/// What the host does with a family, without saying each time which of its jobs is meant.
pub trait Jobs {
    fn found_lights(&self) -> Vec<Found>;
    fn found_keys(&self) -> Vec<Found>;
    fn found_meters(&self) -> Vec<Found>;
    fn lights(&self, id: &str) -> Arc<dyn LightingDevice>;
    fn keys(&self, id: &str) -> Arc<dyn KeyDevice>;
    fn meter(&self, id: &str) -> Arc<dyn MeterDevice>;
}

impl Jobs for PeripheralFamily {
    fn found_lights(&self) -> Vec<Found> {
        Family::<dyn LightingDevice>::find(self).unwrap()
    }
    fn found_keys(&self) -> Vec<Found> {
        Family::<dyn KeyDevice>::find(self).unwrap()
    }
    fn found_meters(&self) -> Vec<Found> {
        Family::<dyn MeterDevice>::find(self).unwrap()
    }
    fn lights(&self, id: &str) -> Arc<dyn LightingDevice> {
        Family::<dyn LightingDevice>::open(self, id, &Options::new(), &soon()).unwrap().unwrap()
    }
    fn keys(&self, id: &str) -> Arc<dyn KeyDevice> {
        Family::<dyn KeyDevice>::open(self, id, &Options::new(), &soon()).unwrap().unwrap()
    }
    fn meter(&self, id: &str) -> Arc<dyn MeterDevice> {
        Family::<dyn MeterDevice>::open(self, id, &Options::new(), &soon()).unwrap().unwrap()
    }
}

/// Somebody who waits for keys, as the app does, until this is dropped.
pub struct Hands {
    is_done: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Hands {
    pub fn on(keys: &Arc<dyn KeyDevice>) -> Self {
        let (keys, is_done) = (keys.clone(), Arc::<AtomicBool>::default());
        let done = is_done.clone();
        let wait = move || while !done.load(SeqCst) && keys.next_key(&Limit::time_only(Duration::from_millis(50))).is_ok() {};
        Self { is_done, thread: Some(thread::spawn(wait)) }
    }
}

impl Drop for Hands {
    fn drop(&mut self) {
        self.is_done.store(true, SeqCst);
        self.thread.take().map(JoinHandle::join);
    }
}

pub fn switch(is_on: bool) -> OptionValue {
    OptionValue::Switch(is_on)
}

pub fn support_tilts(target: &mut Target) {
    for address in 0xb7..=0xbf {
        target.properties.insert(address, vec![if address < 0xbb { 40 } else { 0 }]);
    }
}

pub fn choice(id: &str) -> OptionValue {
    OptionValue::Choice(id.into())
}
