// SPDX-License-Identifier: GPL-3.0-or-later
//! Memory with lights, a pump screen, a mouse and a keyboard. They keep the contracts of `nocue-core` and speak no protocol.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

use nocue_core::{
    color::Rgb,
    device::{
        Device, DeviceError, DeviceIdentity, DeviceResult, Family, Found, LedShape, LedZone, LightingDevice, Measured, MeterDevice, Place,
        ScreenDevice,
    },
    key::{KeyChange, KeyDevice, KeyEvent, KeyInfo, Press},
    limit::Limit,
    option::{DeviceOption, OptionKind, OptionValue, Options},
    sensor::SensorKind,
    state::DeviceKind,
};

fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// All jobs of one thing.
pub struct Thing {
    /// "mouse", for the standard input.
    word: &'static str,
    kind: DeviceKind,
    identity: DeviceIdentity,
    zones: Vec<LedZone>,
    keys: Vec<KeyInfo>,
    has_screen: bool,
    has_battery: bool,
    receiver: Option<Mutex<Roster>>,
    is_there: AtomicBool,
    options: Mutex<Vec<DeviceOption>>,
    events: Mutex<VecDeque<KeyEvent>>,
    pressed: Condvar,
    /// Where the screen shows its pictures.
    picture: PathBuf,
}

pub struct Usb(Vec<Arc<Thing>>);

/// Only stdin changes this simulated K70 receiver. Separate observations let
/// the CLI test wait for a real service event before advancing to the next one.
#[derive(Clone, Copy)]
enum Roster {
    Empty,
    Existing,
    Observed,
    Confirmed,
    Asleep,
    Unreadable,
}

impl Roster {
    fn readings(self) -> Vec<Measured> {
        let flag =
            |id: &str, on| Measured { id: id.into(), name: "WATCH_PRIVATE_SENSOR".into(), kind: SensorKind::Switch, value: f64::from(on) };
        if matches!(self, Self::Unreadable) {
            return vec![flag("radio.readable", false)];
        }
        let paired = !matches!(self, Self::Empty);
        let mut flags = vec![flag("radio.paired", paired)];
        if paired {
            flags.push(flag("radio.1.2B02", !matches!(self, Self::Asleep)));
            if !matches!(self, Self::Existing) {
                flags.push(flag("radio.new.1.2B02", !matches!(self, Self::Observed)));
            }
        }
        flags
    }
}

fn zone(id: &str, name: &str, shape: LedShape, offset: usize, count: usize) -> LedZone {
    LedZone { id: id.into(), name: name.into(), shape, offset, count, places: vec![] }
}

fn option(id: &str, name: &str, group: &str, kind: OptionKind, usual: OptionValue, is_kept: bool) -> DeviceOption {
    DeviceOption { id: id.into(), name: name.into(), group: group.into(), kind, value: usual.clone(), usual, is_kept, reopens: false }
}

impl Usb {
    pub fn new(folder: PathBuf) -> Self {
        let thing = |word, kind, id: &str, name: &str, zones| Thing {
            word,
            kind,
            identity: DeviceIdentity { id: id.into(), name: name.into(), firmware: Some("1.2.3".into()), is_tested: true },
            zones,
            keys: vec![],
            has_screen: false,
            has_battery: false,
            receiver: None,
            is_there: true.into(),
            options: Mutex::default(),
            events: Mutex::default(),
            pressed: Condvar::new(),
            picture: folder.join("screen.jpg"),
        };
        let strip = |n: usize| zone(&format!("dimm{n}"), &format!("Memory module {n}"), LedShape::Strip, 10 * (n - 1), 10);
        let memory = thing("memory", DeviceKind::Lights, "corsair-memory", "Corsair DDR5 memory", vec![strip(1), strip(2)]);
        let screen = Thing { has_screen: true, ..thing("screen", DeviceKind::Screen, "elite-lcd:FAKE", "Elite LCD screen", vec![]) };
        let number = |min, max, step, unit: &str| OptionKind::Number { min, max, step, unit: unit.into() };
        let mouse = Thing {
            has_battery: true,
            options: Mutex::new(vec![
                option("dpi", "Sensitivity", "Sensitivity", number(100, 26_000, 100, "DPI"), OptionValue::Number(800), false),
                option("snap", "Straight lines", "Sensitivity", OptionKind::Switch, OptionValue::Switch(false), true),
                option("sleep", "Sleeps after", "Battery", number(1, 60, 1, "minutes"), OptionValue::Number(10), true),
            ]),
            ..thing(
                "mouse",
                DeviceKind::Mouse,
                "mouse:FAKE",
                "DARK CORE RGB PRO",
                vec![zone("logo", "Logo", LedShape::Dot, 0, 1), zone("wheel", "Wheel", LedShape::Dot, 1, 1)],
            )
        };
        let place = |n: usize| Place { x: (n % 15) as u16 * 100, y: (n / 15) as u16 * 100, width: 95, height: 95 };
        let field = LedZone { places: (0..75).map(place).collect(), ..zone("keys", "Keys", LedShape::Field, 0, 75) };
        let key = |id: &str, name: &str, usual| KeyInfo { id: id.into(), name: name.into(), usual, is_dial: usual.is_some(), place: None };
        let keyboard = Thing {
            keys: vec![
                key("g1", "G1", None),
                key("g2", "G2", None),
                key("dial.left", "Dial to the left", Some(Press::VolumeDown)),
                key("dial.right", "Dial to the right", Some(Press::VolumeUp)),
            ],
            ..thing("keyboard", DeviceKind::Keyboard, "keyboard:FAKE", "K100 RGB", vec![field])
        };
        let receiver = Thing {
            receiver: Some(Mutex::new(Roster::Empty)),
            is_there: false.into(),
            ..thing("receiver", DeviceKind::Accessory, "receiver:WATCH_PRIVATE_DEVICE", "SLIPSTREAM receiver", vec![])
        };
        Self([memory, screen, mouse, keyboard, receiver].map(Arc::new).into())
    }

    pub fn happen(&self, what: &str, how: &str) -> bool {
        let of = |word: &str| self.0.iter().find(|thing| thing.word == word);
        match (what, how) {
            ("receiver", state) if state != "out" => {
                let Some(receiver) = of("receiver") else { return false };
                let Some(roster) = &receiver.receiver else { return false };
                let next = match state {
                    "in" | "empty" => Roster::Empty,
                    "existing" => Roster::Existing,
                    "observed" => Roster::Observed,
                    "confirmed" => Roster::Confirmed,
                    "asleep" => Roster::Asleep,
                    "unreadable" => Roster::Unreadable,
                    _ => return false,
                };
                *lock(roster) = next;
                receiver.is_there.store(true, SeqCst);
                true
            }
            ("click", id) => self.0.iter().any(|thing| {
                let Some(key) = thing.keys.iter().position(|key| key.id == id) else { return false };
                lock(&thing.events).push_back(KeyEvent { key, change: KeyChange::Clicked });
                thing.pressed.notify_all();
                true
            }),
            ("dpi", number) => {
                let (Some(mouse), Ok(number)) = (of("mouse"), number.parse()) else { return false };
                mouse.set("dpi", OptionValue::Number(number))
            }
            (word, "in" | "out") => of(word).map(|thing| thing.is_there.store(how == "in", SeqCst)).is_some(),
            _ => false,
        }
    }
}

impl Thing {
    fn set(&self, id: &str, value: OptionValue) -> bool {
        lock(&self.options)
            .iter_mut()
            .find(|option| option.id == id && option.kind.fits(&value))
            .map(|option| option.value = value)
            .is_some()
    }

    fn check(&self) -> DeviceResult<()> {
        if self.is_there.load(SeqCst) { Ok(()) } else { Err(DeviceError::lost("The device is no longer connected.")) }
    }
}

impl Device for Thing {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(self.kind)
    }
    fn close(&self) {}
    fn options(&self) -> Vec<DeviceOption> {
        lock(&self.options).clone()
    }
    fn set_option(&self, id: &str, value: &OptionValue, _: &Limit) -> DeviceResult<()> {
        self.check()?;
        self.set(id, value.clone()).then_some(()).ok_or_else(|| DeviceError::not_allowed("There is no such option."))
    }
}

impl LightingDevice for Thing {
    fn zones(&self) -> &[LedZone] {
        &self.zones
    }
    fn led_count(&self) -> usize {
        self.zones.iter().map(|zone| zone.count).sum()
    }
    fn max_fps(&self) -> u32 {
        30
    }
    fn show(&self, frame: &[Rgb], _: &Limit) -> DeviceResult<()> {
        self.check()?;
        if frame.len() == self.led_count() { Ok(()) } else { Err(DeviceError::not_allowed("Not one colour for each LED.")) }
    }
}

impl ScreenDevice for Thing {
    fn size(&self) -> (u32, u32) {
        (480, 480)
    }
    fn max_fps(&self) -> u32 {
        24
    }
    fn show_jpeg(&self, jpeg: &[u8], _: &Limit) -> DeviceResult<()> {
        self.check()?;
        let _ = std::fs::write(&self.picture, jpeg);
        Ok(())
    }
    fn set_brightness(&self, _: u8, _: &Limit) -> DeviceResult<()> {
        self.check()
    }
    fn release(&self, _: &Limit) -> DeviceResult<()> {
        Ok(())
    }
}

/// The mouse's battery or the optional receiver's pairing list.
struct Meter(Arc<Thing>);

impl Device for Meter {
    fn identity(&self) -> &DeviceIdentity {
        &self.0.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(self.0.kind)
    }
    fn close(&self) {}
}

impl MeterDevice for Meter {
    fn read(&self, _: &Limit) -> DeviceResult<Vec<Measured>> {
        self.0.check()?;
        if let Some(roster) = &self.0.receiver {
            return Ok(lock(roster).readings());
        }
        Ok(vec![Measured { id: "battery".into(), name: "Battery".into(), kind: SensorKind::Battery, value: 73.0 }])
    }
}

/// The extra keys. Its options belong to its lights.
struct Extra(Arc<Thing>, Mutex<BTreeSet<String>>);

impl Device for Extra {
    fn identity(&self) -> &DeviceIdentity {
        &self.0.identity
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(self.0.kind)
    }
    fn close(&self) {}
}

impl KeyDevice for Extra {
    fn keys(&self) -> &[KeyInfo] {
        &self.0.keys
    }
    fn needs_hands(&self) -> bool {
        true
    }
    fn take_keys(&self, ids: &BTreeSet<String>, _: &Limit) -> DeviceResult<()> {
        lock(&self.1).clone_from(ids);
        self.0.check()
    }
    fn next_key(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        self.0.check()?;
        let events = lock(&self.0.events);
        let wait = limit.remaining().min(Duration::from_millis(400));
        let mut events =
            self.0.pressed.wait_timeout_while(events, wait, |events| events.is_empty()).unwrap_or_else(PoisonError::into_inner).0;
        let taken = lock(&self.1).clone();
        let is_heard = |event: &KeyEvent| self.0.keys.get(event.key).is_some_and(|key| key.usual.is_some() || taken.contains(&key.id));
        Ok(events.pop_front().filter(is_heard))
    }
}

/// Finds what is plugged in, for every job.
pub struct Plugged(pub &'static Usb);

impl Plugged {
    fn find(&self, has_job: fn(&Thing) -> bool) -> DeviceResult<Vec<Found>> {
        let there = self.0.0.iter().filter(|thing| thing.is_there.load(SeqCst) && has_job(thing));
        let found = |thing: &Arc<Thing>| {
            let DeviceIdentity { id, name, is_tested, .. } = thing.identity.clone();
            Found { id, name, parent: None, is_tested }
        };
        Ok(there.map(found).collect())
    }

    /// As the real drivers do it: what does not fit is left out.
    fn open(&self, id: &str, options: &Options) -> Option<Arc<Thing>> {
        let thing = self.0.0.iter().find(|thing| thing.identity.id == id && thing.is_there.load(SeqCst))?;
        let options: BTreeMap<_, _> = options.clone();
        for (id, value) in options {
            thing.set(&id, value);
        }
        Some(thing.clone())
    }
}

impl Family<dyn LightingDevice> for Plugged {
    fn name(&self) -> &str {
        "Simulated lights"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.find(|thing| !thing.zones.is_empty())
    }
    fn open(&self, id: &str, options: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        Ok(self.open(id, options).map(|thing| thing as _))
    }
}

impl Family<dyn ScreenDevice> for Plugged {
    fn name(&self) -> &str {
        "Simulated screens"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.find(|thing| thing.has_screen)
    }
    fn open(&self, id: &str, options: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn ScreenDevice>>> {
        Ok(self.open(id, options).map(|thing| thing as _))
    }
}

impl Family<dyn MeterDevice> for Plugged {
    fn name(&self) -> &str {
        "Simulated batteries"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.find(|thing| thing.has_battery || thing.receiver.is_some())
    }
    fn open(&self, id: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        Ok(self.open(id, &Options::new()).map(|thing| Arc::new(Meter(thing)) as _))
    }
}

impl Family<dyn KeyDevice> for Plugged {
    fn name(&self) -> &str {
        "Simulated keys"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.find(|thing| !thing.keys.is_empty())
    }
    fn open(&self, id: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn KeyDevice>>> {
        Ok(self.open(id, &Options::new()).map(|thing| Arc::new(Extra(thing, Mutex::default())) as _))
    }
}
