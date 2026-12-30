// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from OpenLinkHub, src/devices/{slipstream/slipstream,slipstreamV2/slipstreamV2,k65plusWdongle/k65plusWdongle,katarproW/katarproW}.go
// (getDevices, initAvailableDevices, setDeviceStatus, connectDevice, monitorDevice, backendListener, Stop), by Nikola Jurkovic,
// GPL-3.0-or-later: https://github.com/jurkovic-nikola/OpenLinkHub
// K57 numeric USB and property IDs checked against ckb-next, src/daemon/{usb.h,bragi_proto.h},
// GPL-2.0: https://github.com/ckb-next/ckb-next. No ckb-next code is used.
//! A receiver, and who is behind it.
//!
//! Only the receiver knows who is there, and it has to be asked. So it is a device of its own, and as long as it is open, its family finds what is
//! behind it as well. It never pairs anything: iCUE does that, and the files 05 and 06, which hold the radio key, are never touched.
//!
//! A mouse that sleeps does not answer. It counts as there for a while, so that nothing has to begin from the start when a hand comes back to it.
use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

use nocue_bragi::{SoftwareMode, Wire, Wrapping};
use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceMode, DeviceResult, Fault, Measured, MeterDevice},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
    option::{DeviceOption, OptionValue},
    state::DeviceKind,
};
use nocue_hid::SharedMutex;

use crate::{
    Pace,
    ear::{Ear, Heard, Listener, understand},
    lock,
    mice::KATAR_PRO_WIRELESS,
    model::{Model, Speech, by_product},
    settings::{self, Settings, ask},
    unit::{OWN_TIME, Unit, lock_within, nonce},
};

pub(crate) struct Dongle {
    pub products: &'static [u16],
    pub name: &'static str,
    pub speech: Speech,
    pub list: List,
    /// The codes of the polling rates that it can be given. Everything behind it follows.
    pub rates: &'static [u8],
}

#[derive(Clone, Copy)]
pub(crate) enum List {
    /// Vendor, two bytes, product, number, and an id text.
    Many,
    /// One keyboard: vendor, product and an id text.
    One,
    /// It gives no list, because it only ever has this one.
    Always(&'static Model),
    /// The original K57 receiver identifies its awake keyboard by properties, without a pairing file.
    K57,
}

/// Everything goes to session 2, but for the login, which goes to session 1.
const NEW: Speech = Speech::Session { number: 2, has_login: true };
/// How long to wait for somebody who may well be asleep.
const ANSWER: Duration = Duration::from_millis(300);
/// So often in a row it may fail to say who is there.
const MISSES: u32 = 3;

pub(crate) const DONGLES: &[Dongle] = &[
    Dongle { products: &[0x1B62], name: "K57 RGB WIRELESS receiver", speech: Speech::First, list: List::K57, rates: &[] },
    // slipstream. 1B66 is only known from OpenRGB, which talks to it in the same way.
    Dongle {
        products: &[0x1B65, 0x1B66, 0x1B7F, 0x1B81, 0x1BA6],
        name: "SLIPSTREAM receiver",
        speech: Speech::First,
        list: List::Many,
        rates: &[],
    },
    Dongle { products: &[0x1BDC, 0x2B00], name: "SLIPSTREAM receiver", speech: Speech::First, list: List::Many, rates: &[1, 2, 3, 4] },
    // slipstreamV2
    Dongle { products: &[0x2B1B], name: "SLIPSTREAM V2 receiver", speech: NEW, list: List::Many, rates: &[1, 2, 3, 4, 5, 6, 7] },
    Dongle { products: &[0x2B42], name: "SABRE V3 PRO receiver", speech: NEW, list: List::Many, rates: &[] },
    // k65plusWdongle
    Dongle { products: &[0x2B07], name: "K65 PLUS WIRELESS receiver", speech: Speech::First, list: List::One, rates: &[] },
    // katarproW
    Dongle {
        products: &[0x1B94],
        name: "KATAR PRO WIRELESS receiver",
        speech: Speech::First,
        list: List::Always(&KATAR_PRO_WIRELESS),
        rates: &[],
    },
];

#[derive(Clone)]
pub(crate) struct Child {
    pub number: u8,
    pub model: &'static Model,
    /// What tells it from another one of its kind.
    pub key: Option<String>,
    presence: Presence,
}

#[derive(Clone, Copy)]
enum Presence {
    /// It can be talked to from then on.
    Awake(Instant),
    /// It still counts as there until then.
    Asleep(Instant),
    /// It is somewhere else, or was already asleep when noCUE came.
    Away,
}

pub(crate) struct Plugged {
    pub id: String,
    pub info: HidInfo,
    pub events: Option<HidInfo>,
    pub dongle: &'static Dongle,
}

pub(crate) struct Receiver {
    pub origin: String,
    pub dongle: &'static Dongle,
    identity: DeviceIdentity,
    wire: Wire,
    pace: Pace,
    ear: Mutex<Option<Ear>>,
    settings: Mutex<Settings>,
    children: Mutex<Vec<Child>>,
    /// Numbers of those who are awake, but whom noCUE did not find in the list.
    strangers: AtomicU8,
    /// By their numbers. The one who listens has to tell them what it hears.
    units: Mutex<Vec<(u8, Weak<Unit>)>>,
    is_ours: Mutex<bool>,
    /// When to ask next who is there.
    due: Mutex<Instant>,
    misses: AtomicU32,
    /// Nobody new comes in.
    is_ending: AtomicBool,
    is_closed: AtomicBool,
}

impl Receiver {
    pub fn open(plugged: Plugged, hid: &dyn HidSystem, mutex: Arc<SharedMutex>, pace: Pace, limit: &Limit) -> DeviceResult<Arc<Self>> {
        let Plugged { id, info, events, dongle } = plugged;
        let wire = connect(hid.open(&info)?, dongle.speech, mutex, limit)?;
        let firmware = Some(crate::version(wire.call(limit).firmware()?));
        let settings = if dongle.rates.is_empty() { Settings::nothing() } else { Settings::read_rate(dongle.rates, &wire, limit)? };
        let receiver = Arc::new(Self {
            origin: info.path,
            dongle,
            identity: DeviceIdentity { id, name: dongle.name.into(), firmware, is_tested: false },
            wire,
            pace,
            ear: Mutex::new(None),
            settings: Mutex::new(settings),
            children: Mutex::default(),
            strangers: AtomicU8::new(0),
            units: Mutex::default(),
            is_ours: Mutex::new(false),
            due: Mutex::new(Instant::now() + pace.radio),
            misses: AtomicU32::new(0),
            is_ending: AtomicBool::new(false),
            is_closed: AtomicBool::new(false),
        });
        let result = receiver.ask_who_is_there(limit);
        // Without this it still tells the battery of everybody, but nobody would hear the buttons.
        if !matches!(dongle.list, List::K57)
            && let Some(connection) = events.and_then(|info| hid.open(&info).ok())
        {
            *lock(&receiver.ear) = Ear::start(connection, Arc::downgrade(&receiver) as Weak<dyn Listener>).ok();
        }
        let result = result.and_then(|()| receiver.ask_who_is_awake(limit)).map(|bits| receiver.now_awake(bits, Duration::ZERO));
        if let Err(e) = result {
            receiver.end();
            return Err(e);
        }
        Ok(receiver)
    }

    pub fn can_hear(&self) -> bool {
        lock(&self.ear).is_some()
    }

    pub fn is_open(&self) -> bool {
        !self.is_ending.load(SeqCst)
    }

    /// Everybody behind it goes back to their own mode first.
    pub fn end(&self) {
        for unit in self.stop_taking() {
            unit.end();
        }
        if self.is_closed.swap(true, SeqCst) {
            return;
        }
        if *lock(&self.is_ours) {
            let limit = Limit::time_only(OWN_TIME);
            for rest in (1..=3).rev() {
                let result = self.wire.call(&limit.at_most(limit.remaining() / rest)).set_mode(DeviceMode::Onboard);
                if result.map_or_else(|e| e.is_lost(), |()| true) {
                    break;
                }
            }
        }
        self.hang_up();
    }

    /// It is gone, and with it everybody behind it.
    pub fn fail(&self) {
        for unit in self.stop_taking() {
            unit.fail();
        }
        if !self.is_closed.swap(true, SeqCst) {
            self.hang_up();
        }
    }

    fn stop_taking(&self) -> Vec<Arc<Unit>> {
        let units = lock(&self.units);
        self.is_ending.store(true, SeqCst);
        units.iter().filter_map(|(_, unit)| unit.upgrade()).collect()
    }

    fn hang_up(&self) {
        self.wire.close();
        let ear = lock(&self.ear).take();
        if let Some(ear) = ear {
            ear.stop(&Limit::time_only(OWN_TIME));
        }
    }

    fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.is_closed.load(SeqCst) {
            return Err(DeviceError::lost(format!("The {} was disconnected.", self.dongle.name)));
        }
        limit.check()
    }

    /// Before anybody behind it can be controlled.
    pub fn take(&self, limit: &Limit) -> DeviceResult<()> {
        let mut is_ours = lock_within(&self.is_ours, limit)?;
        if !*is_ours {
            // Also if the answer gets lost: it has to be sent back then.
            *is_ours = true;
            if let Err(e) = self.wire.call(limit).software(SoftwareMode::Normal) {
                *is_ours = self.wire.call(&Limit::time_only(OWN_TIME)).set_mode(DeviceMode::Onboard).is_err();
                return Err(e);
            }
        }
        Ok(())
    }

    /// The connection to one of them. The numbers begin with 1.
    pub fn wire_to(&self, number: u8) -> DeviceResult<Wire> {
        self.wire.at(match self.dongle.speech {
            Speech::First => Wrapping::V1(number),
            Speech::Session { .. } => Wrapping::Session { target: number, session: 1 },
        })
    }

    /// False if it is about to close.
    pub fn attach(&self, number: u8, unit: &Arc<Unit>) -> bool {
        let mut units = lock(&self.units);
        units.retain(|(_, unit)| unit.strong_count() > 0);
        if self.is_open() {
            units.push((number, Arc::downgrade(unit)));
        }
        self.is_open()
    }

    fn units(&self) -> Vec<(u8, Arc<Unit>)> {
        lock(&self.units).iter().filter_map(|(number, unit)| Some((*number, unit.upgrade()?))).collect()
    }

    // ---- Who is there

    /// Those that answer, and those in use that have fallen asleep not long ago.
    pub fn children(&self) -> Vec<Child> {
        let units = self.units();
        let is_in_use = |number| units.iter().any(|(of, unit)| *of == number && unit.is_open());
        let is_there = |child: &&Child| match child.presence {
            Presence::Awake(from) => Instant::now() >= from,
            Presence::Asleep(until) => Instant::now() < until && is_in_use(child.number),
            Presence::Away => false,
        };
        lock(&self.children).iter().filter(is_there).cloned().collect()
    }

    fn presence(&self, number: u8) -> Presence {
        let children = lock(&self.children);
        let child = children.iter().find(|child| child.number == number).filter(|_| !self.is_closed.load(SeqCst));
        child.map_or(Presence::Away, |child| child.presence)
    }

    pub fn knows(&self, number: u8) -> bool {
        match self.presence(number) {
            Presence::Awake(_) => true,
            Presence::Asleep(until) => Instant::now() < until,
            Presence::Away => false,
        }
    }

    /// Awake for long enough that it can be talked to.
    pub fn is_awake(&self, number: u8) -> bool {
        matches!(self.presence(number), Presence::Awake(from) if Instant::now() >= from)
    }

    /// Somebody behind it says nothing any more.
    pub fn ask_soon(&self) {
        *lock(&self.due) = Instant::now();
    }

    fn ask_who_is_there(&self, limit: &Limit) -> DeviceResult<()> {
        let found = match self.dongle.list {
            List::Always(model) => vec![(1, model, None)],
            List::K57 => return Ok(()),
            kind => {
                // It may well tell this in its own mode. Only if not it is worth taking control.
                let list = match self.wire.call(limit).paired() {
                    Err(e) if e.fault == Fault::BadReply => {
                        self.take(limit)?;
                        self.wire.call(limit).paired()?
                    }
                    list => list?,
                };
                read_list(&list, kind)
            }
        };
        let mut changed = Vec::new();
        {
            let mut children = lock(&self.children);
            let old = std::mem::take(&mut *children);
            for (number, model, key) in found {
                let known = old.iter().find(|child| child.number == number && child.key == key && child.model.name == model.name);
                children.push(Child { number, model, key, presence: known.map_or(Presence::Away, |child| child.presence) });
                changed.extend(known.is_none().then_some(number));
            }
        }
        for (_, unit) in self.units().iter().filter(|(number, _)| changed.contains(number)) {
            // Somebody else has its number now.
            unit.fail();
        }
        Ok(())
    }

    /// Somebody is awake who was not in the list. Perhaps iCUE has paired it meanwhile. One look for each number is enough, because it may also be
    /// something that noCUE does not know at all.
    fn see_who_is_new(&self, bits: u8, limit: &Limit) -> DeviceResult<()> {
        if matches!(self.dongle.list, List::K57) {
            return Ok(());
        }
        let known = lock(&self.children).iter().fold(1, |bits, child| bits | 1 << child.number);
        let new = bits & !known & !self.strangers.load(SeqCst);
        if new != 0 {
            self.ask_who_is_there(limit)?;
            self.strangers.fetch_or(new, SeqCst);
        }
        Ok(())
    }

    /// One bit for each number.
    fn ask_who_is_awake(&self, limit: &Limit) -> DeviceResult<u8> {
        if matches!(self.dongle.list, List::K57) {
            return self.k57_awake(limit);
        }
        if let Some([bits]) = ask::<1>(&self.wire, 0x36, limit)? {
            return Ok(bits);
        }
        let numbers: Vec<_> = lock(&self.children).iter().map(|child| child.number).collect();
        let mut bits = 0;
        for number in numbers {
            match greet(&self.wire_to(number)?, self.dongle.speech, &limit.at_most(ANSWER)) {
                Ok(()) => bits |= 1 << number,
                Err(e) if matches!(e.fault, Fault::ConnectionLost | Fault::Stopped) => return Err(e),
                Err(_) => {}
            }
        }
        Ok(bits)
    }

    /// Only one keyboard, on whichever target is awake. Never guess its address or trust a wake notification alone.
    fn k57_awake(&self, limit: &Limit) -> DeviceResult<u8> {
        let bits = ask::<1>(&self.wire, 0x36, limit)?.map_or(0, |[bits]| bits & !1);
        if bits == 0 {
            return Ok(0);
        }
        let number = bits.trailing_zeros() as u8;
        let wire = self.wire_to(number)?;
        const PRODUCT: u16 = 0x1B6E;
        if bits.count_ones() != 1
            || ask::<2>(&wire, 0x11, limit)? != Some(crate::CORSAIR.to_le_bytes())
            || ask::<2>(&wire, 0x12, limit)? != Some(PRODUCT.to_le_bytes())
        {
            // A new or ambiguous identity is different from a keyboard that went to sleep.
            lock(&self.children).clear();
            return Ok(0);
        }
        let Some(model) = by_product(PRODUCT) else { return Ok(0) };
        let mut children = lock(&self.children);
        if !children.iter().any(|child| child.number == number) {
            children.clear();
            children.push(Child { number, model, key: None, presence: Presence::Away });
        }
        Ok(bits)
    }

    /// `settle`: how long somebody who has just come needs until it can be talked to.
    fn now_awake(&self, bits: u8, settle: Duration) {
        let now = Instant::now();
        let mut changed = Vec::new();
        for child in lock(&self.children).iter_mut() {
            let is_awake = u32::from(bits) >> child.number & 1 == 1;
            match child.presence {
                Presence::Awake(_) if !is_awake => child.presence = Presence::Asleep(now + self.pace.patience),
                Presence::Asleep(_) | Presence::Away if is_awake => child.presence = Presence::Awake(now + settle),
                _ => continue,
            }
            changed.push(child.number);
        }
        for (_, unit) in self.units().iter().filter(|(number, _)| changed.contains(number)) {
            // It begins in its own mode when it wakes up.
            unit.forget();
        }
    }

    fn settling(&self) -> Duration {
        // slipstream.go and slipstreamV2.go, connectDelay
        if self.dongle.speech == Speech::First { self.pace.settle } else { 2 * self.pace.settle }
    }

    fn look_after(&self, limit: &Limit) -> DeviceResult<()> {
        if *lock_within(&self.is_ours, limit)? {
            greet(&self.wire, self.dongle.speech, limit)?;
        }
        // In case somebody has come or gone without a word.
        let bits = self.ask_who_is_awake(limit)?;
        self.see_who_is_new(bits, limit)?;
        self.now_awake(bits, self.settling());
        Ok(())
    }
}

/// Without a word from the PC it may think that nobody is there.
fn greet(wire: &Wire, speech: Speech, limit: &Limit) -> DeviceResult<()> {
    match speech {
        Speech::First => wire.call(limit).ping(),
        Speech::Session { .. } => ask::<1>(wire, 0xE1, limit).map(|_| ()),
    }
}

fn connect(hid: Box<dyn HidConnection>, speech: Speech, mutex: Arc<SharedMutex>, limit: &Limit) -> DeviceResult<Wire> {
    let Speech::Session { number, .. } = speech else { return Wire::new(hid, Wrapping::V1(0), mutex) };
    let wire = Wire::new(hid, Wrapping::Session { target: 0, session: 1 }, mutex)?;
    wire.call(limit).login(nonce())?;
    wire.at(Wrapping::Session { target: 0, session: number })
}

impl Device for Receiver {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::Accessory)
    }

    fn close(&self) {
        self.end();
    }

    fn options(&self) -> Vec<DeviceOption> {
        lock(&self.settings).list()
    }

    fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        self.check(limit)?;
        let item = lock(&self.settings).find(id).cloned().filter(|item| item.option.kind.fits(value));
        let Some(register) = item.and_then(|item| item.register) else {
            return Err(DeviceError::not_allowed(format!("The {} does not have that setting, or not that value.", self.dongle.name)));
        };
        match settings::write(register, value, &self.wire, limit) {
            Err(e) if e.fault == Fault::BadReply => {
                self.take(limit)?;
                settings::write(register, value, &self.wire, limit)?;
            }
            result => result?,
        }
        lock(&self.settings).remember(id, value.clone());
        Ok(())
    }
}

impl MeterDevice for Receiver {
    /// It has nothing to tell about itself, but somebody has to ask it now and then who is there.
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        self.check(limit)?;
        {
            let mut due = lock(&self.due);
            if Instant::now() < *due {
                return Ok(Vec::new());
            }
            *due = Instant::now() + self.pace.radio;
        }
        match self.look_after(limit) {
            Ok(()) => self.misses.store(0, SeqCst),
            Err(e) if e.is_lost() => {
                self.fail();
                return Err(e);
            }
            Err(e) if e.fault == Fault::Stopped || self.misses.fetch_add(1, SeqCst) + 1 >= MISSES => return Err(e),
            Err(_) => {}
        }
        Ok(Vec::new())
    }
}

/// Number, model and key of everybody in the list whom noCUE knows. It comes from a device, so any of it may be nonsense.
fn read_list(list: &[u8], kind: List) -> Vec<(u8, &'static Model, Option<String>)> {
    let count = list.get(2).copied().unwrap_or_default();
    if count > 7 || matches!(kind, List::One) && count != 1 {
        return Vec::new();
    }
    let mut rest = list.get(3..).unwrap_or_default();
    let mut found = Vec::new();
    let mut addresses = 0u8;
    for _ in 0..count {
        let (vendor, product, number, id) = match kind {
            List::Many => {
                let (Some(&[v1, v2, _, _, low, high, number, len]), Some(after)) = (rest.first_chunk(), rest.get(8..)) else {
                    return Vec::new();
                };
                let Some((id, after)) = after.split_at_checked(len.into()) else { return Vec::new() };
                rest = after;
                // One alone is always number 1, whatever the list says.
                ([v1, v2], u16::from_le_bytes([low, high]), if count == 1 { 1 } else { number }, id)
            }
            List::One => {
                let (Some(&[v1, v2, low, high, len]), Some(after)) = (rest.first_chunk(), rest.get(5..)) else { break };
                let Some(id) = after.get(..len.into()) else { break };
                let product = u16::from_le_bytes([low, high]);
                if !matches!(product, 0x2B10 | 0x2B11 | 0x2B23) {
                    break;
                }
                ([v1, v2], product, 1, id)
            }
            List::Always(_) | List::K57 => break,
        };
        // A repeated target gives no way to know whose settings would change.
        if !(1..=7).contains(&number) {
            continue;
        }
        if addresses & (1 << number) != 0 {
            return Vec::new();
        }
        addresses |= 1 << number;
        if vendor == crate::CORSAIR.to_le_bytes()
            && let Some(model) = by_product(product).filter(|model| model.has_battery)
        {
            found.push((number, model, crate::sensible(std::str::from_utf8(id).ok())));
        }
    }
    found
}

impl Listener for Receiver {
    fn hear(&self, report: &[u8]) {
        match understand(report, self.dongle.speech) {
            Some((_, Heard::Changed { property: 0x36, value: [bits, _] })) => self.now_awake(bits, self.settling()),
            Some((number, heard)) => {
                for (_, unit) in self.units().iter().filter(|(of, _)| *of == number) {
                    unit.heard(heard);
                }
            }
            None => {}
        }
    }

    fn tick(&self) {
        for (_, unit) in self.units() {
            unit.look_around();
        }
    }

    fn lost(&self) {
        self.fail();
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(product: u16, number: u8, id: &[u8]) -> Vec<u8> {
        let [low, high] = product.to_le_bytes();
        [&[0x1C, 0x1B, 0, 0, low, high, number, id.len() as u8], id].concat()
    }

    #[test]
    fn lists_of_every_kind() {
        let two = [vec![1, 0, 2], entry(0x1BDB, 2, b"ABC123"), entry(0x1BAB, 3, b"DEF456"), vec![0; 30]].concat();
        let found = read_list(&two, List::Many);
        let brief: Vec<_> = found.iter().map(|(number, model, key)| (*number, model.name, key.as_deref())).collect();
        assert_eq!(brief, [(2, "SCIMITAR RGB ELITE WIRELESS", Some("ABC123")), (3, "K100 AIR WIRELESS", Some("DEF456"))]);
        // slipstream.go getDevices: with one device the number is 1.
        let one = [vec![1, 0, 1], entry(0x1BF1, 2, b"\x01\x02")].concat();
        let found = read_list(&one, List::Many);
        assert_eq!((found[0].0, found[0].1.name, found[0].2.as_deref()), (1, "M75 WIRELESS", None));
        // k65plusWdongle.go getDevices
        let k65 = [&[1, 0, 1, 0x1C, 0x1B, 0x10, 0x2B, 4], &b"K65P"[..], &[0; 20]].concat();
        let found = read_list(&k65, List::One);
        assert_eq!((found[0].0, found[0].1.name, found[0].2.as_deref()), (1, "K65 PLUS WIRELESS", Some("K65P")));
    }

    #[test]
    fn nonsense_in_a_list() {
        for list in [&[][..], &[1], &[1, 0], &[1, 0, 0], &[1, 0, 255], &[1, 0, 7, 9, 9], &[0xFF; 60]] {
            for kind in [List::Many, List::One] {
                assert!(read_list(list, kind).is_empty());
            }
        }
        // An id that is longer than the list, and numbers that nobody can have.
        let mut long = [vec![1, 0, 1], entry(0x1BF1, 1, b"ABC")].concat();
        long[10] = 200;
        assert!(read_list(&long, List::Many).is_empty());
        let mut foreign = [vec![1, 0, 1], entry(0x1BAB, 1, b"ABC")].concat();
        foreign[3] = 0;
        assert!(read_list(&foreign, List::Many).is_empty());
        assert!(read_list(&[1, 0, 1, 0x1C, 0x1B, 0x10, 0x2B, 3], List::One).is_empty());
        assert!(read_list(&[1, 0, 1, 0x1C, 0x1B, 0xAB, 0x1B, 0], List::One).is_empty());
        let ambiguous = [vec![1, 0, 2], entry(0x1BAB, 1, b"ABC"), entry(0x1BF1, 1, b"XYZ")].concat();
        assert!(read_list(&ambiguous, List::Many).is_empty());
        for number in [0, 8, 255] {
            let list = [vec![1, 0, 2], entry(0x1BF1, number, b"ABC"), entry(0x1BF1, number, b"ABC")].concat();
            assert!(read_list(&list, List::Many).is_empty());
        }
    }
}
