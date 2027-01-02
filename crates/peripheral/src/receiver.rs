// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from OpenLinkHub, src/devices/{slipstream/slipstream,slipstreamV2/slipstreamV2,k65plusWdongle/k65plusWdongle,katarproW/katarproW}.go
// (getDevices, initAvailableDevices, setDeviceStatus, connectDevice, monitorDevice, backendListener, Stop), by Nikola Jurkovic,
// GPL-3.0-or-later: https://github.com/jurkovic-nikola/OpenLinkHub
// K57 numeric USB and property IDs checked against ckb-next, src/daemon/{usb.h,bragi_proto.h},
// GPL-2.0: https://github.com/ckb-next/ckb-next. No ckb-next code is used.
//! A receiver, and who is behind it.
//!
//! Only the receiver knows who is there, and it has to be asked. So it is a device of its own, and as long as it is open, its family finds what is
//! behind it as well. It can confirm a new pairing made elsewhere while open. It never creates a pairing or opens the radio files 05 and 06.
//!
//! A mouse that sleeps does not answer. It counts as there for a while, so that nothing has to begin from the start when a hand comes back to it.
use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

use nocue_bragi::{SoftwareMode, Wire, Wrapping};
use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceMode, DeviceResult, Fault, Measured, MeterDevice},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
    option::{DeviceOption, OptionValue},
    sensor::SensorKind,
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

const K65_PLUS: &[u16] = &[0x2B10, 0x2B11, 0x2B23];

impl Dongle {
    // Check the dedicated receivers and the SLIPSTREAM generation without changing slot diagnostics.
    fn can_verify(&self, child: &Child) -> bool {
        match self.list {
            List::One => K65_PLUS.contains(&child.product),
            List::Many if self.products == [0x2B42] => child.product == 0x2B43,
            List::Many if self.speech == Speech::First => child.model.speech == Speech::First && !K65_PLUS.contains(&child.product),
            List::Many => child.model.speech != Speech::First,
            List::K57 | List::Always(_) => false,
        }
    }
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
    pub product: u16,
    /// What tells it from another one of its kind.
    pub key: Option<String>,
    presence: Presence,
}

impl Child {
    fn same(&self, other: &Self) -> bool {
        self.number == other.number && self.product == other.product && self.key == other.key
    }
}

#[derive(Default)]
struct Roster {
    children: Vec<Child>,
    // Keep unknown entries for diagnostics only. They must never become command targets.
    unsupported: Vec<(u8, u16, u16)>,
    awake: u8,
    checked: Option<Instant>,
    /// Slots added or replaced since the receiver opened, and the subset confirmed online at least once.
    added: u8,
    verified: u8,
}

impl Roster {
    /// A second list must agree on slot, product and private identity in a poll that found the slot online.
    /// A wake notification alone cannot confirm a pairing. After an unreadable list start with a fresh baseline.
    fn track_pairings(&mut self, prior: &Self, dongle: &Dongle, online: u8) {
        if prior.checked.is_none() || self.checked.is_none() {
            return;
        }
        for child in &self.children {
            if !dongle.can_verify(child)
                || child.key.is_none()
                || self.children.iter().any(|other| other.number != child.number && other.key == child.key)
            {
                continue;
            }
            let slot = 1 << child.number;
            if prior.children.iter().any(|old| old.same(child)) {
                self.added |= prior.added & slot;
                self.verified |= prior.added & slot & (prior.verified | online);
            } else {
                // Multipoint can renumber the original peer. An anonymous entry may also have regained its ID.
                let known = prior.children.iter().any(|old| old.key == child.key || old.key.is_none() && old.product == child.product);
                if !known {
                    self.added |= slot;
                }
            }
        }
    }

    fn readings(&self, list: List) -> Vec<Measured> {
        let flag = |id: String, name: String, on| Measured { id, name, kind: SensorKind::Switch, value: f64::from(on) };
        match list {
            List::Always(model) => return vec![flag("radio.connected".into(), format!("{} connected", model.name), self.awake & 2 != 0)],
            List::K57 => return vec![flag("radio.connected".into(), "K57 RGB WIRELESS connected".into(), self.awake != 0)],
            _ => {}
        }
        if self.checked.is_none() {
            return vec![flag("radio.readable".into(), "Pairing list readable".into(), false)];
        }
        let paired = !self.children.is_empty() || !self.unsupported.is_empty();
        let mut readings = vec![flag("radio.paired".into(), "Devices paired".into(), paired)];
        for slot in 1..=7 {
            let connected = self.awake & (1 << slot) != 0;
            if let Some(child) = self.children.iter().find(|c| c.number == slot) {
                // Neither the receiver's raw ID text nor a serial belongs in a reading.
                let id = format!("radio.{slot}.{:04X}", child.product);
                readings.push(flag(id, format!("{slot} · {} connected", child.model.name), connected));
                if self.added & (1 << slot) != 0 {
                    let id = format!("radio.new.{slot}.{:04X}", child.product);
                    readings.push(flag(
                        id,
                        format!("{slot} · {} new pairing verified", child.model.name),
                        self.verified & (1 << slot) != 0,
                    ));
                }
            } else if let Some((_, vendor, product)) = self.unsupported.iter().find(|(n, ..)| *n == slot) {
                let id = format!("radio.{slot}.unsupported.{vendor:04X}.{product:04X}");
                readings.push(flag(id, format!("{slot} · Unsupported {vendor:04X}:{product:04X} paired"), true));
            } else if connected {
                readings.push(flag(format!("radio.{slot}.unknown"), format!("{slot} · Unidentified device connected"), true));
            }
        }
        readings
    }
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
    listen_after: Mutex<(Instant, Duration)>,
    settings: Mutex<Settings>,
    roster: Mutex<Roster>,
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
            listen_after: Mutex::new((Instant::now(), Duration::from_secs(1))),
            settings: Mutex::new(settings),
            roster: Mutex::default(),
            units: Mutex::default(),
            is_ours: Mutex::new(false),
            due: Mutex::new(Instant::now() + pace.radio),
            misses: AtomicU32::new(0),
            is_ending: AtomicBool::new(false),
            is_closed: AtomicBool::new(false),
        });
        let result = receiver.ask_who_is_there(limit, None);
        if let Some(info) = events {
            receiver.listen(hid, &info);
        }
        let result = result.and_then(|()| {
            let bits = receiver.ask_who_is_awake(limit)?;
            let empty = {
                let roster = lock(&receiver.roster);
                roster.checked.is_some() && roster.children.is_empty() && roster.unsupported.is_empty()
            };
            if empty && bits & !1 != 0 {
                let mut roster = Roster { checked: Some(Instant::now()), ..Roster::default() };
                receiver.identify(&mut roster, bits, limit)?;
                receiver.replace_roster(roster, bits);
            }
            receiver.now_awake(bits, Duration::ZERO);
            Ok(())
        });
        if let Err(e) = result {
            receiver.end();
            return Err(e);
        }
        Ok(receiver)
    }

    /// The event collection can be installed later than the command collection.
    pub fn listen(self: &Arc<Self>, hid: &dyn HidSystem, info: &HidInfo) {
        if matches!(self.dongle.list, List::K57) || self.can_hear() || !self.is_open() {
            return;
        }
        let Ok(mut retry) = self.listen_after.try_lock() else { return };
        if Instant::now() < retry.0 || self.can_hear() {
            return;
        }
        if let Ok(connection) = hid.open(info) {
            if connection.info() != info {
                connection.close();
            } else if let Ok(listener) = Ear::start(connection, Arc::downgrade(self) as Weak<dyn Listener>) {
                let mut ear = lock(&self.ear);
                if self.is_open() {
                    *ear = Some(listener);
                }
                return;
            }
        }
        *retry = (Instant::now() + retry.1, (retry.1 * 2).min(Duration::from_secs(30)));
    }

    pub fn can_hear(&self) -> bool {
        lock(&self.ear).is_some()
    }

    pub fn keyboard_keys(&self, child: &Child) -> bool {
        matches!(self.dongle.list, List::Many | List::One)
            && child.key.is_some()
            && child.model.waits_for.is_none()
            && child.model.products.contains(&child.product)
            && self.button_reports()
            && self.wire_to(child.number).ok().and_then(|wire| wire.wireless_keys(child.product)).is_some()
    }

    pub fn button_reports(&self) -> bool {
        lock(&self.ear).as_ref().is_some_and(Ear::button_reports)
    }

    /// A slot can change owners between roster polls, even without a sleep event.
    /// Check the original pairing again without calling back into units under their control locks.
    pub fn confirm_child(&self, child: &Child, limit: &Limit) -> DeviceResult<()> {
        if !self.is_awake(child.number) {
            return Err(DeviceError::lost("The wireless device is not ready."));
        }
        self.confirm_pairing(child, limit)
    }

    pub fn confirm_pairing(&self, child: &Child, limit: &Limit) -> DeviceResult<()> {
        let list = self.wire.call(limit).paired()?;
        if child.key.is_some()
            && self.connected(child)
            && read_list(&list, self.dongle.list).is_some_and(|roster| roster.children.iter().any(|current| child.same(current)))
        {
            return Ok(());
        }
        self.ask_soon();
        Err(DeviceError::lost("The wireless pairing changed. Reconnect the device."))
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
    pub fn attach(&self, child: &Child, unit: &Arc<Unit>) -> bool {
        let mut units = lock(&self.units);
        units.retain(|(_, unit)| unit.strong_count() > 0);
        // Discovery and opening are separate. A slot may have changed owners in between.
        if !self.is_open() || !lock(&self.roster).children.iter().any(|current| child.same(current)) {
            return false;
        }
        units.push((child.number, Arc::downgrade(unit)));
        true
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
        lock(&self.roster).children.iter().filter(is_there).cloned().collect()
    }

    fn presence(&self, number: u8) -> Presence {
        let roster = lock(&self.roster);
        let child = roster.children.iter().find(|child| child.number == number).filter(|_| !self.is_closed.load(SeqCst));
        child.map_or(Presence::Away, |child| child.presence)
    }

    pub fn knows(&self, number: u8) -> bool {
        match self.presence(number) {
            Presence::Awake(_) => true,
            Presence::Asleep(until) => Instant::now() < until,
            Presence::Away => false,
        }
    }

    /// A handback can be needed during the settling interval. Never address a replacement.
    pub fn connected(&self, child: &Child) -> bool {
        !self.is_closed.load(SeqCst)
            && lock(&self.roster).children.iter().any(|c| c.same(child) && matches!(c.presence, Presence::Awake(_)))
    }

    /// Awake for long enough that it can be talked to.
    pub fn is_awake(&self, number: u8) -> bool {
        matches!(self.presence(number), Presence::Awake(from) if Instant::now() >= from)
    }

    /// Somebody behind it says nothing any more.
    pub fn ask_soon(&self) {
        *lock(&self.due) = Instant::now();
    }

    /// At open there is no preceding poll of the connected slots.
    fn ask_who_is_there(&self, limit: &Limit, online: Option<u8>) -> DeviceResult<()> {
        let next = match self.dongle.list {
            List::Always(model) => {
                let child = Child { number: 1, model, product: 0, key: None, presence: Presence::Away };
                Roster { children: vec![child], ..Roster::default() }
            }
            List::K57 => return Ok(()),
            kind => {
                // Some receivers require software mode to open the list initially.
                // A background refresh must never take control or change a setting.
                let list = match self.wire.call(limit).paired() {
                    Err(e) if online.is_none() && e.fault == Fault::BadReply => {
                        self.take(limit)?;
                        self.wire.call(limit).paired()?
                    }
                    Err(e) if e.fault == Fault::BadReply => {
                        // The transport rejects impossible counts before we can parse the list.
                        self.replace_roster(Roster::default(), 0);
                        return Ok(());
                    }
                    list => list?,
                };
                let mut roster = read_list(&list, kind).unwrap_or_default();
                if let Some(bits) = online
                    && roster.checked.is_some()
                    && roster.children.is_empty()
                    && roster.unsupported.is_empty()
                {
                    self.identify(&mut roster, bits, limit)?;
                }
                roster
            }
        };
        self.replace_roster(next, online.unwrap_or_default());
        Ok(())
    }

    // Some SLIPSTREAM firmware reports zero entries despite an awake mouse.
    // Require an intact empty list and independent vendor/product replies. Never
    // infer a serial, verify a new pairing or enable key-only writes from these.
    fn identify(&self, roster: &mut Roster, bits: u8, limit: &Limit) -> DeviceResult<()> {
        for number in 1..=7 {
            if bits & (1 << number) == 0 || matches!(self.dongle.list, List::One) && (number != 1 || bits & !1 != 2) {
                continue;
            }
            let wire = self.wire_to(number)?;
            let probe = limit.at_most(ANSWER);
            let identity = || -> DeviceResult<Option<u16>> {
                if ask::<2>(&wire, 0x11, &probe)? != Some(crate::CORSAIR.to_le_bytes()) {
                    return Ok(None);
                }
                Ok(ask::<2>(&wire, 0x12, &probe)?.map(u16::from_le_bytes))
            };
            let product = match identity() {
                Ok(Some(pid)) => pid,
                Err(e) if e.is_lost() || e.fault == Fault::Stopped => return Err(e),
                _ => continue,
            };
            let Some(model) = by_product(product).filter(|m| m.has_battery) else { continue };
            let child = Child { number, model, product, key: None, presence: Presence::Away };
            if self.dongle.can_verify(&child) {
                roster.children.push(child);
            }
        }
        Ok(())
    }

    fn replace_roster(&self, mut next: Roster, online: u8) {
        let removed: Vec<_> = {
            // Keep attach() from registering a stale handle during the swap.
            let units = lock(&self.units);
            let mut previous = lock(&self.roster);
            next.track_pairings(&previous, self.dongle, online);
            let mut unchanged = 0u8;
            for child in &mut next.children {
                if let Some(old) = previous.children.iter().find(|old| child.same(old)) {
                    child.presence = old.presence;
                    unchanged |= 1 << child.number;
                }
            }
            next.awake = previous.awake & unchanged;
            *previous = next;
            units.iter().filter(|(number, _)| unchanged & (1 << number) == 0).filter_map(|(_, unit)| unit.upgrade()).collect()
        };
        // A removed child may have been replaced. Never send it a goodbye on the old address.
        for unit in removed {
            unit.fail();
        }
    }

    fn see_who_is_new(&self, bits: u8, limit: &Limit) -> DeviceResult<()> {
        if !matches!(self.dongle.list, List::Many | List::One) {
            return Ok(());
        }
        let refresh = {
            let roster = lock(&self.roster);
            // Confirm a new, connected peer at the next radio poll. Sleeping peers can wait until they wake.
            let pending = roster.added & !roster.verified;
            bits & !1 & (!roster.awake | pending) != 0 || roster.checked.is_none_or(|when| when.elapsed() >= self.pace.roster)
        };
        if refresh {
            self.ask_who_is_there(limit, Some(bits))?;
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
        let numbers: Vec<_> = lock(&self.roster).children.iter().map(|child| child.number).collect();
        let mut bits = 0;
        for number in numbers {
            match greet(&self.wire_to(number)?, self.dongle.speech, &limit.at_most(ANSWER)) {
                Ok(true) => bits |= 1 << number,
                Err(e) if matches!(e.fault, Fault::ConnectionLost | Fault::Stopped) => return Err(e),
                Ok(false) | Err(_) => {}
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
            self.replace_roster(Roster::default(), 0);
            return Ok(0);
        }
        let Some(model) = by_product(PRODUCT) else { return Ok(0) };
        if !lock(&self.roster).children.iter().any(|child| child.number == number) {
            let child = Child { number, model, product: PRODUCT, key: None, presence: Presence::Away };
            self.replace_roster(Roster { children: vec![child], ..Roster::default() }, 0);
        }
        Ok(bits)
    }

    /// `settle`: how long somebody who has just come needs until it can be talked to.
    fn now_awake(&self, bits: u8, settle: Duration) {
        let now = Instant::now();
        let mut changed = Vec::new();
        let mut roster = lock(&self.roster);
        roster.awake = bits & !1;
        for child in &mut roster.children {
            let is_awake = u32::from(bits) >> child.number & 1 == 1;
            match child.presence {
                Presence::Awake(_) if !is_awake => child.presence = Presence::Asleep(now + self.pace.patience),
                Presence::Asleep(_) | Presence::Away if is_awake => child.presence = Presence::Awake(now + settle),
                _ => continue,
            }
            changed.push(child.number);
        }
        drop(roster);
        for (_, unit) in self.units().iter().filter(|(number, unit)| changed.contains(number) && unit.is_open()) {
            unit.link_changed();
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

/// A refused heartbeat property is not evidence that a peer is online.
fn greet(wire: &Wire, speech: Speech, limit: &Limit) -> DeviceResult<bool> {
    match speech {
        Speech::First => wire.call(limit).ping().map(|()| true),
        Speech::Session { .. } => ask::<1>(wire, 0xE1, limit).map(|reply| reply.is_some()),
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
        let mut settings = lock_within(&self.settings, limit)?;
        let item = settings.find(id).filter(|item| item.option.kind.fits(value));
        let Some(register) = item.and_then(|item| item.register) else {
            return Err(DeviceError::not_allowed(format!("The {} does not have that setting, or not that value.", self.dongle.name)));
        };
        match settings::write(register, value, &self.wire, limit) {
            Err(e) if e.fault == Fault::BadReply => {
                // A lost acknowledgement is not a reason to change modes or write a second time.
                let Some(actual) = settings::read(register, &self.wire, limit)? else { return Err(e) };
                if &actual != value {
                    self.take(limit)?;
                    settings::write(register, value, &self.wire, limit)?;
                }
            }
            result => result?,
        }
        if settings::read(register, &self.wire, limit)?.as_ref() != Some(value) {
            return Err(DeviceError::bad_reply("The receiver did not confirm its polling rate. Check the rate after it reconnects."));
        }
        settings.remember(id, value.clone());
        Ok(())
    }
}

impl MeterDevice for Receiver {
    fn read(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        self.check(limit)?;
        let readings = || {
            if self.misses.load(SeqCst) == 0 { lock(&self.roster).readings(self.dongle.list) } else { Vec::new() }
        };
        {
            let mut due = lock(&self.due);
            if Instant::now() < *due {
                return Ok(readings());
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
        Ok(readings())
    }
}

/// A damaged list gives no reliable identity, even for slots parsed before the error.
/// An intact but empty list can still be checked against the awake targets.
fn read_list(list: &[u8], kind: List) -> Option<Roster> {
    let count = *list.get(2)?;
    if count > 7 || matches!(kind, List::One) && count > 1 {
        return None;
    }
    let mut rest = list.get(3..)?;
    let mut roster = Roster { checked: Some(Instant::now()), ..Roster::default() };
    let mut addresses = 0u8;
    for _ in 0..count {
        let (vendor, product, number, len) = match kind {
            List::Many => {
                let (&[v1, v2, _, _, low, high, number, len], after) = rest.split_first_chunk()?;
                rest = after;
                // One alone is always number 1, whatever the list says.
                ([v1, v2], u16::from_le_bytes([low, high]), if count == 1 { 1 } else { number }, len)
            }
            List::One => {
                let (&[v1, v2, low, high, len], after) = rest.split_first_chunk()?;
                rest = after;
                ([v1, v2], u16::from_le_bytes([low, high]), 1, len)
            }
            List::Always(_) | List::K57 => return None,
        };
        let (id, after) = rest.split_at_checked(len.into())?;
        rest = after;
        // A repeated target gives no way to know whose settings would change.
        if !(1..=7).contains(&number) || addresses & (1 << number) != 0 {
            return None;
        }
        addresses |= 1 << number;
        let vendor = u16::from_le_bytes(vendor);
        if vendor == crate::CORSAIR
            && (!matches!(kind, List::One) || K65_PLUS.contains(&product))
            && let Some(model) = by_product(product).filter(|model| model.has_battery)
        {
            let key = crate::sensible(std::str::from_utf8(id).ok());
            roster.children.push(Child { number, model, product, key, presence: Presence::Away });
        } else {
            roster.unsupported.push((number, vendor, product));
        }
    }
    Some(roster)
}

impl Listener for Receiver {
    fn hear(&self, report: &[u8]) {
        match understand(report, self.dongle.speech) {
            Some((_, Heard::Changed { property: 0x36, value: [bits, _] })) => {
                let prior = lock(&self.roster).awake;
                if matches!(self.dongle.list, List::Many | List::One) && bits & !1 & !prior != 0 {
                    // Apply sleep immediately. Verify the occupant of any waking slot before restoring settings.
                    self.now_awake(bits & prior, self.settling());
                    self.ask_soon();
                } else {
                    self.now_awake(bits, self.settling());
                }
            }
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

    fn known(list: &[u8], kind: List) -> Vec<(u8, &'static Model, Option<String>)> {
        read_list(list, kind).unwrap_or_default().children.into_iter().map(|c| (c.number, c.model, c.key)).collect()
    }

    #[test]
    fn lists_of_every_kind() {
        let two = [vec![1, 0, 2], entry(0x1BDB, 2, b"ABC123"), entry(0x1BAB, 3, b"DEF456"), vec![0; 30]].concat();
        let found = known(&two, List::Many);
        let brief: Vec<_> = found.iter().map(|(number, model, key)| (*number, model.name, key.as_deref())).collect();
        assert_eq!(brief, [(2, "SCIMITAR RGB ELITE WIRELESS", Some("ABC123")), (3, "K100 AIR WIRELESS", Some("DEF456"))]);
        // slipstream.go getDevices: with one device the number is 1.
        let one = [vec![1, 0, 1], entry(0x1BF1, 2, b"\x01\x02")].concat();
        let found = known(&one, List::Many);
        assert_eq!((found[0].0, found[0].1.name, found[0].2.as_deref()), (1, "M75 WIRELESS", None));
        // k65plusWdongle.go getDevices
        let k65 = [&[1, 0, 1, 0x1C, 0x1B, 0x10, 0x2B, 4], &b"K65P"[..], &[0; 20]].concat();
        let found = known(&k65, List::One);
        assert_eq!((found[0].0, found[0].1.name, found[0].2.as_deref()), (1, "K65 PLUS WIRELESS", Some("K65P")));
    }

    #[test]
    fn nonsense_in_a_list() {
        for list in [&[][..], &[1], &[1, 0], &[1, 0, 0], &[1, 0, 255], &[1, 0, 7, 9, 9], &[0xFF; 60]] {
            for kind in [List::Many, List::One] {
                assert!(known(list, kind).is_empty());
            }
        }
        // An id that is longer than the list, and numbers that nobody can have.
        let mut long = [vec![1, 0, 1], entry(0x1BF1, 1, b"ABC")].concat();
        long[10] = 200;
        assert!(known(&long, List::Many).is_empty());
        let mut foreign = [vec![1, 0, 1], entry(0x1BAB, 1, b"ABC")].concat();
        foreign[3] = 0;
        assert!(known(&foreign, List::Many).is_empty());
        assert!(known(&[1, 0, 1, 0x1C, 0x1B, 0x10, 0x2B, 3], List::One).is_empty());
        assert!(known(&[1, 0, 1, 0x1C, 0x1B, 0xAB, 0x1B, 0], List::One).is_empty());
        let ambiguous = [vec![1, 0, 2], entry(0x1BAB, 1, b"ABC"), entry(0x1BF1, 1, b"XYZ")].concat();
        assert!(known(&ambiguous, List::Many).is_empty());
        for number in [0, 8, 255] {
            let list = [vec![1, 0, 2], entry(0x1BF1, number, b"ABC"), entry(0x1BF1, number, b"ABC")].concat();
            assert!(known(&list, List::Many).is_empty());
        }
    }
}
