// SPDX-License-Identifier: GPL-3.0-or-later
//! Corsair mice, keyboards and mouse mats by cable or through a receiver. The SABRE V2 meter uses a separate protocol.
//!
//! One family for everything that they do: their lights, their keys and their battery are opened one by one, but share one connection (`unit`).
//! What a model has is in the tables `mice` and `keyboards`. Whoever hangs on a receiver is only found while the receiver itself is open, as a
//! meter (`receiver`).
//!
//! Read `unit` first. It says what these devices stop doing as soon as a program shows their lights.
#![forbid(unsafe_code)]

mod board;
mod ear;
mod face;
mod firmware;
mod keyboards;
mod keys;
mod mice;
mod model;
mod receiver;
mod sabre;
mod scuf;
mod settings;
mod share;
mod unit;

#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicU64, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

use nocue_bragi::{Wire, Wrapping};
use nocue_core::{
    device::{Device, DeviceError, DeviceResult, Family, Found, LightingDevice, MeterDevice},
    hid::{HidInfo, HidSystem},
    key::KeyDevice,
    limit::Limit,
    option::Options,
    state::DeviceKind,
};
use nocue_hid::SharedMutex;

pub use scuf::{SCUF_PRODUCTS, SCUF_VENDOR, ScufFamily};

use crate::{
    model::{Model, Speech, all, by_product},
    receiver::{DONGLES, Dongle, Plugged, Receiver},
    settings::RATE,
    share::{Role, Share},
    unit::{Link, Parts, Unit, accept_no, lock_within},
};

const CORSAIR: u16 = 0x1B1C;
/// The collections of a device that speak Bragi: one for questions and answers, and one for what it says by itself.
const BRAGI: u16 = 0xFF42;
const QUESTIONS: u16 = 1;
const EVENTS: u16 = 2;

/// How long things take. Tests are in more of a hurry.
#[derive(Clone, Copy)]
pub(crate) struct Pace {
    /// After the last call of `next_key` there is somebody who presses keys for this long.
    pub hands: Duration,
    /// How often a device hears that somebody is there.
    pub ping: Duration,
    /// The same for a receiver and whoever is behind it.
    pub radio: Duration,
    /// Check for a replacement in the same slot even if the connection bits never changed.
    pub roster: Duration,
    pub battery: Duration,
    /// The same picture is sent again after this long, in case the device has lost it.
    pub repeat: Duration,
    /// How long all lights of a mouse show its DPI step.
    pub flash: Duration,
    /// Somebody who has just come to a receiver needs this long until it can be talked to.
    pub settle: Duration,
    /// How long a device that has fallen asleep still counts as there.
    pub patience: Duration,
    /// Within this time a setting that a device does not keep is put back a few times only.
    pub restore: Duration,
}

const REAL: Pace = Pace {
    hands: Duration::from_secs(2),
    ping: Duration::from_secs(20),
    radio: Duration::from_secs(10),
    roster: Duration::from_secs(60),
    battery: Duration::from_secs(60),
    repeat: Duration::from_secs(10),
    flash: Duration::from_millis(700),
    settle: Duration::from_secs(5),
    patience: Duration::from_secs(60 * 60),
    restore: Duration::from_secs(6 * 60 * 60),
};
/// Memory wears out. One that forgets everything each time it is plugged in must not be written to for ever.
const RESTORES: usize = 4;
// Bound the wear history even when the same USB port keeps changing identity.
const MAX_SETTINGS: usize = 4096;

/// Shared by the family and devices whose options arrive after open.
struct Restores {
    entries: Mutex<HashMap<(String, String), Vec<Instant>>>,
    window: Duration,
}

impl Restores {
    fn may_restore(&self, device: &str, option: &str) -> bool {
        let mut restored = lock(&self.entries);
        let key = (device.into(), option.into());
        if restored.len() >= MAX_SETTINGS && !restored.contains_key(&key) {
            restored.retain(|_, times| times.last().is_some_and(|time| time.elapsed() < self.window));
            // Dropping a live record could allow more than four writes.
            if restored.len() >= MAX_SETTINGS {
                return false;
            }
        }
        let times = restored.entry(key).or_default();
        times.retain(|time| time.elapsed() < self.window);
        let may = times.len() < RESTORES;
        if may {
            times.push(Instant::now());
        }
        may
    }
}

/// Register it for lights, for keys and as a meter.
pub struct PeripheralFamily {
    hid: Arc<dyn HidSystem>,
    firmware: Option<Arc<firmware::Gate>>,
    pace: Pace,
    units: Places<Unit>,
    receivers: Places<Receiver>,
    sabres: Places<sabre::Meter>,
    /// Keep an existing ID while its origin remains present, including when a twin arrives or leaves.
    names: Mutex<HashMap<String, String>>,
    /// When a kept setting was last put back without the user having touched it, by the ids of the device and the setting.
    restored: Arc<Restores>,
}

/// One place for each open or opening device. Whoever opens it holds the place meanwhile, so nobody opens it twice.
struct Places<T>(Mutex<HashMap<String, Arc<Mutex<Weak<T>>>>>);

impl<T> Places<T> {
    fn of(&self, id: &str) -> Arc<Mutex<Weak<T>>> {
        let mut places = lock(&self.0);
        // A concurrent opener may still be waiting for its turn before it
        // installs a weak reference. Keep its slot even if it looks empty.
        places.retain(|_, slot| Arc::strong_count(slot) > 1 || !slot.try_lock().is_ok_and(|known| known.strong_count() == 0));
        places.entry(id.into()).or_default().clone()
    }

    /// Everything that is open. One that is just being opened is left out.
    fn all(&self) -> Vec<Arc<T>> {
        let places: Vec<_> = lock(&self.0).values().cloned().collect();
        places.iter().filter_map(|place| place.try_lock().ok()?.upgrade()).collect()
    }
}

/// Something that is plugged in, or behind an open receiver.
struct Spot {
    found: Found,
    origin: String,
    place: String,
    what: What,
}

impl Spot {
    fn events_changed(&self, unit: &Unit) -> bool {
        unit.model.has_keys()
            && matches!((&unit.link, &self.what),
            (Link::Cable { events: before }, What::Cable { events: now, .. }) if before != now)
    }
}

enum What {
    Cable { info: HidInfo, events: Option<HidInfo>, model: &'static Model },
    Radio { receiver: Arc<Receiver>, child: receiver::Child },
    Receiver { info: HidInfo, events: Option<HidInfo>, dongle: &'static Dongle },
    Sabre { info: HidInfo, model: &'static sabre::Model },
}

impl What {
    fn fits(&self, role: Role) -> bool {
        match self {
            Self::Cable { model, .. } => role.fits(model, true),
            Self::Radio { receiver, child } => {
                role.fits(child.model, false) || (role == Role::Keys && child.model.keyboard().is_some() && receiver.keyboard_keys(child))
            }
            Self::Receiver { .. } | Self::Sabre { .. } => false,
        }
    }

    fn is_by_cable(&self) -> bool {
        !matches!(self, Self::Radio { .. })
    }
}

impl PeripheralFamily {
    pub fn new(hid: Arc<dyn HidSystem>) -> Self {
        Self::with_pace(hid, REAL)
    }

    fn with_pace(hid: Arc<dyn HidSystem>, pace: Pace) -> Self {
        Self {
            hid,
            firmware: None,
            pace,
            units: Places(Mutex::default()),
            receivers: Places(Mutex::default()),
            sabres: Places(Mutex::default()),
            names: Mutex::default(),
            restored: Arc::new(Restores { entries: Mutex::default(), window: pace.restore }),
        }
    }

    /// Everything that is there now, always in the same order. Sends nothing.
    fn scan(&self) -> DeviceResult<Vec<Spot>> {
        let mut all = self.hid.enumerate(CORSAIR)?;
        all.retain(|info| info.vendor_id == CORSAIR);
        let mut spots = Vec::new();
        for info in all.iter().filter(|info| sabre::is_command_port(info)) {
            let Some(model) = sabre::model(info.product_id) else { continue };
            if all.iter().any(|other| other.path != info.path && is_same(info, other) && sabre::is_command_port(other)) {
                continue;
            }
            let key = sensible(info.serial.as_deref()).unwrap_or_else(|| info.place());
            let id = format!("sabre:{:04X}-{key}", info.product_id);
            let found = Found { id, name: model.name.into(), is_tested: false, parent: None };
            let what = What::Sabre { info: info.clone(), model };
            spots.push(Spot { found, origin: info.path.clone(), place: place(info), what });
        }
        all.retain(|info| info.usage_page == BRAGI);
        all.sort_by(|a, b| a.path.cmp(&b.path));
        let of = |usage: u16| all.iter().filter(move |info| info.usage == usage);
        for info in of(QUESTIONS) {
            // If a device has this collection twice, the first one counts.
            if of(QUESTIONS).any(|other| is_same(info, other) && other.interface < info.interface) {
                continue;
            }
            let events: Vec<_> = of(EVENTS).filter(|other| is_same(info, other)).collect();
            // Two devices of one kind without a serial number: nobody knows who of them says what.
            let is_alone = of(QUESTIONS).filter(|other| is_same(info, other) && other.interface == info.interface).count() == 1;
            let events = if let [events] = events[..] { is_alone.then(|| events.clone()) } else { None };
            let (kind, name, is_tested, key, what);
            if let Some(model) = by_product(info.product_id) {
                (kind, name, is_tested) = (model.kind(), model.name, model.is_tested);
                key = info.serial.as_deref().filter(|_| !model.is_nameless);
                what = What::Cable { info: info.clone(), events, model };
            } else if let Some(dongle) = DONGLES.iter().find(|dongle| dongle.products.contains(&info.product_id)) {
                (kind, name, is_tested, key) = (DeviceKind::Accessory, dongle.name, false, info.serial.as_deref());
                what = What::Receiver { info: info.clone(), events, dongle };
            } else {
                continue;
            }
            let key = sensible(key).unwrap_or_else(|| format!("{:04X}", info.product_id));
            let prefix = if matches!(what, What::Receiver { .. }) { "receiver" } else { prefix(kind) };
            let found = Found { id: format!("{prefix}:{key}"), name: name.into(), parent: None, is_tested };
            spots.push(Spot { found, origin: info.path.clone(), place: place(info), what });
        }
        let receivers = self.receivers.all();
        for receiver in &receivers {
            if let Some(Spot { what: What::Receiver { events: Some(events), .. }, .. }) =
                spots.iter().find(|spot| spot.origin == receiver.origin)
            {
                receiver.listen(&*self.hid, events);
            }
        }
        let mut names = lock(&self.names);
        tell_apart(&mut spots, &names);
        let cables = spots.len();
        for receiver in receivers {
            let Some(own) = spots
                .iter()
                .find(|spot| spot.origin == receiver.origin && spot.found.id == receiver.identity().id)
                .filter(|_| receiver.is_open())
            else {
                continue;
            };
            let (parent, at) = (own.found.id.clone(), own.place.clone());
            for child in receiver.children() {
                let (number, model) = (child.number, child.model);
                let product = model.products.first().or(receiver.dongle.products.first()).copied().unwrap_or_default();
                let key = child.key.clone().filter(|_| !model.is_nameless).unwrap_or_else(|| format!("{product:04X}"));
                let id = format!("{}:{key}", prefix(model.kind()));
                // At the cable it can do more.
                if spots.iter().any(|spot| spot.found.id == id && spot.what.is_by_cable()) {
                    continue;
                }
                let found = Found { id, name: model.name.into(), parent: Some(parent.clone()), is_tested: model.is_tested };
                let what = What::Radio { receiver: receiver.clone(), child };
                spots.push(Spot { found, origin: format!("{}#{number}", receiver.origin), place: format!("{at}-{number}"), what });
            }
        }
        tell_apart(&mut spots[cables..], &names);
        *names = spots.iter().map(|spot| (spot.origin.clone(), spot.found.id.clone())).collect();
        spots.sort_by(|a, b| a.found.id.cmp(&b.found.id));
        Ok(spots)
    }

    fn find_all(&self, fits: impl Fn(&What) -> bool) -> DeviceResult<Vec<Found>> {
        let spots = self.scan()?;
        self.let_go_of_missing(&spots);
        Ok(spots.into_iter().filter(|spot| fits(&spot.what)).map(|spot| spot.found).collect())
    }

    /// Whatever has been unplugged must not stay open, and neither must a mouse behind its receiver that is at the cable now.
    fn let_go_of_missing(&self, spots: &[Spot]) {
        let is_there = |origin: &str, id: &str| spots.iter().any(|spot| spot.origin == origin && spot.found.id == id);
        for unit in self.units.all() {
            match unit.link {
                // If Windows was wrong about that, it gets its goodbye.
                Link::Cable { .. } if !is_there(&unit.origin, &unit.id) => unit.end(),
                Link::Cable { .. } if spots.iter().any(|spot| spot.origin == unit.origin && spot.events_changed(&unit)) => unit.end(),
                Link::Radio { .. }
                    if spots.iter().any(|spot| {
                        (spot.found.id == unit.id && spot.what.is_by_cable()) || (spot.origin == unit.origin && spot.found.id != unit.id)
                    }) =>
                {
                    unit.fail()
                }
                _ => {}
            }
        }
        for receiver in self.receivers.all().iter().filter(|receiver| !is_there(&receiver.origin, &receiver.identity().id)) {
            receiver.end();
        }
        for meter in self.sabres.all().iter().filter(|meter| !is_there(meter.origin(), &meter.identity().id)) {
            meter.close();
        }
    }

    fn open_job(&self, role: Role, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<Share>>> {
        let place = self.units.of(id);
        let mut held = lock_within(&place, limit)?;
        let Some(spot) = self.scan()?.into_iter().find(|spot| spot.found.id == id && spot.what.fits(role)) else { return Ok(None) };
        let known = held.upgrade();
        if let Some(old) = &known {
            if old.origin != spot.origin {
                old.fail();
            } else if spot.events_changed(old) || (role != Role::Meter && old.dpi_available(limit)?) {
                // A meter or idle key worker can outlive the initial, incomplete USB scan or DPI query.
                old.end();
            }
        }
        let (unit, is_new) = match known.filter(|unit| unit.origin == spot.origin && unit.join()) {
            Some(unit) => (unit, false),
            None => {
                let Some(unit) = self.connect(spot, limit)? else { return Ok(None) };
                *held = Arc::downgrade(&unit);
                (unit, true)
            }
        };
        let share = Share::new(unit.clone(), role);
        if let Some(problem) = unit.problem.filter(|_| role != Role::Meter) {
            return Err(DeviceError::bad_reply(format!("noCUE leaves the lights of the {} alone: {problem}.", unit.model.name)));
        }
        if is_new || share.has_options() {
            self.restore(&unit, options, limit)?;
        }
        if let Some(gate) = &self.firmware {
            gate.remember(&unit)?;
        }
        Ok(Some(Arc::new(share)))
    }

    /// One user has joined it already.
    fn connect(&self, spot: Spot, limit: &Limit) -> DeviceResult<Option<Arc<Unit>>> {
        let Spot { found: Found { id, .. }, origin, what, .. } = spot;
        let (hid, pace) = (self.hid.clone(), self.pace);
        let unit = match what {
            What::Cable { info, events, model } => {
                let wrapping = match model.speech {
                    Speech::First => Wrapping::V1(0),
                    Speech::Session { number, .. } => Wrapping::Session { target: 0, session: number },
                };
                let wire = Wire::new(hid.open(&info)?, wrapping, own_mutex())?;
                if self.firmware.is_some() && nocue_core::firmware::model(info.product_id).is_some() {
                    // Never restore settings or enter software mode on an unknown runtime.
                    wire.call(limit).mode()?;
                }
                Unit::open(Parts { id, origin, model, link: Link::Cable { events }, wire, hid, pace }, limit)?
            }
            What::Radio { receiver, child } => {
                let (number, model) = (child.number, child.model);
                let wire = receiver.wire_to(number)?;
                let link = Link::Radio { receiver: receiver.clone(), child: child.clone() };
                let unit = Unit::open(Parts { id, origin, model, link, wire, hid, pace }, limit)?;
                if !receiver.attach(&child, &unit) {
                    unit.fail();
                    return Ok(None);
                }
                unit
            }
            What::Receiver { .. } | What::Sabre { .. } => return Ok(None),
        };
        Ok(unit.join().then_some(unit))
    }

    /// What the user has set before. Whatever the device has already is not written again.
    fn restore(&self, unit: &Unit, wanted: &Options, limit: &Limit) -> DeviceResult<()> {
        unit.remember_wireless(wanted, &self.restored);
        let mut options = unit.options();
        // After a new polling rate, some of them leave and come back.
        options.sort_by_key(|option| option.id == RATE);
        for option in options {
            // This one changes the mouse, but it is a one-off user action, never a preference.
            if option.id == unit::CALIBRATION {
                continue;
            }
            let Some(value) = wanted.get(&option.id).filter(|value| **value != option.value && option.kind.fits(value)) else { continue };
            if !option.is_kept || self.may_restore(&unit.id, &option.id) {
                accept_no(unit.set_option(&option.id, value, limit))?;
            }
        }
        Ok(())
    }

    fn may_restore(&self, device: &str, option: &str) -> bool {
        self.restored.may_restore(device, option)
    }

    fn open_receiver(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<Receiver>>> {
        let place = self.receivers.of(id);
        let mut held = lock_within(&place, limit)?;
        let Some(spot) = self.scan()?.into_iter().find(|spot| spot.found.id == id) else { return Ok(None) };
        let What::Receiver { info, events, dongle } = spot.what else { return Ok(None) };
        if let Some(old) = held.upgrade() {
            if old.is_open() && old.origin == spot.origin {
                return Ok(Some(old));
            }
            old.end();
        }
        let plugged = Plugged { id: id.into(), info, events, dongle };
        let receiver = Receiver::open(plugged, &*self.hid, own_mutex(), self.pace, limit)?;
        *held = Arc::downgrade(&receiver);
        for option in receiver.options() {
            let value = options.get(&option.id).filter(|value| **value != option.value && option.kind.fits(value));
            if let Some(value) = value.filter(|_| self.may_restore(id, &option.id)) {
                accept_no(receiver.set_option(&option.id, value, limit))?;
            }
        }
        Ok(Some(receiver))
    }

    fn products_of(role: Role) -> Vec<u16> {
        all().filter(|model| role.fits(model, true)).flat_map(|model| model.products).copied().collect()
    }

    fn open_sabre(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        let place = self.sabres.of(id);
        let mut held = lock_within(&place, limit)?;
        let Some(spot) = self.scan()?.into_iter().find(|spot| spot.found.id == id) else { return Ok(None) };
        let What::Sabre { info, model } = spot.what else { return Ok(None) };
        if let Some(old) = held.upgrade() {
            if old.is_open() && old.origin() == info.path {
                return Ok(Some(old));
            }
            old.close();
        }
        let meter = Arc::new(sabre::Meter::new(spot.found, self.hid.open(&info)?, model, options, self.restored.clone()));
        *held = Arc::downgrade(&meter);
        Ok(Some(meter))
    }
}

impl Family<dyn LightingDevice> for PeripheralFamily {
    fn name(&self) -> &str {
        "Mouse, keyboard or mat"
    }

    fn products(&self) -> Vec<u16> {
        Self::products_of(Role::Lights)
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.find_all(|what| what.fits(Role::Lights))
    }

    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        Ok(self.open_job(Role::Lights, id, options, limit)?.map(|share| share as Arc<dyn LightingDevice>))
    }
}

impl Family<dyn KeyDevice> for PeripheralFamily {
    fn name(&self) -> &str {
        "Mouse or keyboard"
    }

    fn products(&self) -> Vec<u16> {
        Self::products_of(Role::Keys)
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.find_all(|what| what.fits(Role::Keys))
    }

    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn KeyDevice>>> {
        Ok(self.open_job(Role::Keys, id, options, limit)?.map(|share| share as Arc<dyn KeyDevice>))
    }
}

/// Batteries, and the receivers. As long as nobody has opened a receiver, nobody finds what is behind it.
impl Family<dyn MeterDevice> for PeripheralFamily {
    fn name(&self) -> &str {
        "Wireless mouse or keyboard, or its receiver"
    }

    fn products(&self) -> Vec<u16> {
        let receivers = DONGLES.iter().flat_map(|dongle| dongle.products).copied();
        Self::products_of(Role::Meter).into_iter().chain(receivers).chain(sabre::MODELS.iter().map(|model| model.product)).collect()
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.find_all(|what| matches!(what, What::Receiver { .. } | What::Sabre { .. }) || what.fits(Role::Meter))
    }

    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        if id.starts_with("receiver:") {
            return Ok(self.open_receiver(id, options, limit)?.map(|receiver| receiver as Arc<dyn MeterDevice>));
        }
        if id.starts_with("sabre:") {
            return self.open_sabre(id, options, limit);
        }
        Ok(self.open_job(Role::Meter, id, options, limit)?.map(|share| share as Arc<dyn MeterDevice>))
    }
}

/// Other programs take turns with coolers only, and a cooler must never wait for a light. So each connection has a turn of its own.
fn own_mutex() -> Arc<SharedMutex> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let name = format!(r"Local\noCUE peripheral {} {}", std::process::id(), COUNT.fetch_add(1, SeqCst));
    Arc::new(SharedMutex::new(&name))
}

fn is_same(one: &HidInfo, other: &HidInfo) -> bool {
    one.product_id == other.product_id && one.serial == other.serial
}

fn prefix(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Mouse => "mouse",
        DeviceKind::Keyboard => "keyboard",
        _ => "mat",
    }
}

/// An id that a device tells about itself, if it can be one. Some have only zeros or nothing there.
fn sensible(id: Option<&str>) -> Option<String> {
    let id = id?.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    let first = id.bytes().next()?;
    let is_plain = id.bytes().all(|c| c.is_ascii_graphic() && !matches!(c, b'/' | b'\\' | b'@'));
    let says_something = id.bytes().any(|c| c != first);
    (is_plain && says_something && id.len() <= 64).then(|| id.into())
}

/// Where it is plugged in: the third part of a path such as `\\?\hid#vid_1b1c&pid_1b9b&mi_01&col01#8&2d8f1e6&0&0000#{...}`.
fn place(info: &HidInfo) -> String {
    info.path
        .split('#')
        .nth(2)
        .filter(|s| !s.is_empty() && !s.contains(['/', '\\']) && !s.chars().any(char::is_control))
        .map_or_else(|| info.place(), str::to_ascii_lowercase)
}

/// Start ambiguous groups with location IDs. A later arrival must not rename an existing device.
fn tell_apart(spots: &mut [Spot], previous: &HashMap<String, String>) {
    let ids: Vec<_> = spots.iter().map(|spot| spot.found.id.clone()).collect();
    for spot in spots {
        let old = previous.get(&spot.origin);
        if old == Some(&spot.found.id) {
            continue;
        }
        let located = format!("{}@{}", spot.found.id, spot.place);
        if old == Some(&located) || ids.iter().filter(|id| **id == spot.found.id).count() > 1 {
            spot.found.id = located;
        }
    }
}

fn version([major, minor, low, high]: [u8; 4]) -> String {
    format!("{major}.{minor}.{}", u16::from_le_bytes([low, high]))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
