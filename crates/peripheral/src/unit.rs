// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from OpenLinkHub, src/devices: m75WU, darkcorergbproWU, m65rgbultra (Init, toggleDPI, ModifyDpi, sniperMode, keepAlive, Stop), m75W,
// nightswordv2W (Connect, setDeviceLogin, StopInternal), k70core, k60rgbpro, k55proXT (triggerKeyAssignment, setupPerformance,
// setBrightnessLevel), slipstream (sleepMonitor), by Nikola Jurkovic, GPL-3.0-or-later: https://github.com/jurkovic-nikola/OpenLinkHub
//! One mouse, keyboard or mat, shared by everything that noCUE does with it.
//!
//! **Lights cost keys.** They only show in software mode, and there a device stops doing what is more than typing or clicking: it steps no DPI,
//! dims nothing, locks nothing, and a dial does nothing at all. It only reports. So as long as noCUE shows the lights, this does all of that in
//! its place. What it cannot do, because a key has to be pressed in the session of the user, goes to whoever waits in `next_key`. A device with
//! such keys only gives its lights while somebody waits there. **Without hands there is no software mode**, whatever the caller does.
//!
//! **When the program dies**, a K55 goes back to its own lights within a minute, but a K70 CORE keeps its dial dead until it is unplugged
//! (OpenRGB). For the others nobody knows. The next start sets everything up again.
//!
//! Nothing here is stored in the device but the settings that the user changes, each of them once. The sensitivity goes through the same check,
//! although it changes with every press of a button, as with iCUE: what counts in software mode cannot be what the mouse keeps.
use std::{
    collections::{BTreeSet, VecDeque},
    hash::{BuildHasher, Hasher, RandomState},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError, Weak,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_bragi::{File, Handle, SoftwareMode, Wire};
use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceIdentity, DeviceMode, DeviceResult, Fault, Measured},
    hid::{HidInfo, HidSystem},
    key::{KeyChange, KeyEvent},
    limit::Limit,
    option::{DeviceOption, OptionValue, Options},
    sensor::SensorKind,
};

use crate::{
    Pace,
    board::Layout,
    ear::{Ear, Heard, Listener, Pressed, understand},
    face::{Face, encode, row},
    keys::{self, FN},
    model::{Body, Duty, Job, Key, Model, Mouse, Speech, StepLight},
    receiver::{Child, List, Receiver},
    settings::{
        self, BRIGHTNESS, DPI_COLOR, DPI_LIGHT, DPI_STEP, LOCKED, NEVER, OWN, Register, SLEEP, SNIPER, SNIPER_COLOR, Settings, ask, keep,
    },
};

mod calibration;
pub(crate) use calibration::CALIBRATION;

/// How long the driver itself takes for one thing, when nobody else has set a limit.
pub(crate) const OWN_TIME: Duration = Duration::from_millis(400);
/// So many frames in a row may get lost before that is an error.
const MISSES: u32 = 4;
/// Steps of the brightness keys, in percent.
const LEVEL_STEP: i32 = 20;
/// For a wireless mouse that does not say when it goes to sleep, in minutes. As in the reference.
const USUAL_SLEEP: u32 = 15;

pub(crate) enum Link {
    /// What it says without being asked comes here.
    Cable {
        events: Option<HidInfo>,
    },
    Radio {
        receiver: Arc<Receiver>,
        child: Child,
    },
}

pub(crate) struct Unit {
    pub id: String,
    /// Tells this connection from any other one to the same device.
    pub origin: String,
    pub model: &'static Model,
    pub identity: DeviceIdentity,
    pub face: Face,
    /// Why its lights cannot be had, although it answers.
    pub problem: Option<&'static str>,
    pub link: Link,
    wire: Wire,
    hid: Arc<dyn HidSystem>,
    pace: Pace,
    me: Weak<Unit>,
    /// It knows who talks to it.
    is_known: Mutex<bool>,
    /// The registers of the sensitivity that this mouse has, and what was in them when noCUE came.
    dpi: Vec<(u8, u16)>,
    /// `Some` while noCUE is in control. Whoever wants to change that holds it for as long as that takes.
    control: Mutex<Option<Control>>,
    /// The same as `control`, for those who must not wait.
    is_ours: AtomicBool,
    /// It has gone back to its own mode by itself.
    has_left: AtomicBool,
    // A lost radio link need not mean the device actually slept.
    owes_goodbye: AtomicBool,
    /// Held by whoever sends a picture.
    painting: Mutex<()>,
    state: Mutex<State>,
    /// Something is in `State::events`, or everything is over.
    heard: Condvar,
    jobs: Mutex<usize>,
    is_closed: AtomicBool,
}

struct Control {
    /// Behind a receiver, that one listens for all.
    ear: Option<Ear>,
    /// The full key map, or just the requested extra key numbers for a wireless keyboard.
    map: Option<Vec<u8>>,
}

struct State {
    settings: Settings,
    // A lock colour only exists during key control. Other options can arrive on a later battery poll.
    lock_color: Option<[u8; 3]>,
    wireless: Option<(Options, Arc<crate::Restores>)>,
    pending_flash: Option<(String, Register, OptionValue)>,
    /// The Game Mode notification is a hint. Only a fresh record can expose Rapid Trigger.
    check_rapid: bool,
    calibration: Option<calibration::Calibration>,
    /// The last one that was asked for, in the order of `Face::lights`.
    frame: Vec<Rgb>,
    /// What the device shows, and since when.
    shown: Option<(Vec<u8>, Instant)>,
    /// Something but the frame has changed.
    is_stale: bool,
    /// All lights show this colour until then.
    flash: Option<(Rgb, Instant)>,
    misses: u32,
    /// Somebody wants to see its lights.
    shines: bool,
    /// Somebody presses keys, at least until then.
    hands: Option<Instant>,
    /// Places in `Face::keys` that the user has given another job.
    taken: BTreeSet<usize>,
    /// Settings that wait until it wakes up.
    due: BTreeSet<String>,
    pressed: Pressed,
    /// Number, place in Face::keys and who handled the press, even if the assignment changes.
    down: Vec<(u8, usize, bool)>,
    events: VecDeque<KeyEvent>,
    is_sniping: bool,
    battery: Battery,
    pinged: Instant,
    /// Giving it back has failed. Try again then.
    retry: Instant,
    /// It has said nothing, so leave it alone until then.
    quiet: Instant,
    /// Nobody has touched it for so long that it may sleep.
    rests: bool,
    /// Somebody has used it since it was taken or rested.
    was_used: bool,
}

#[derive(Default)]
struct Battery {
    /// In tenths of a percent.
    level: Option<u16>,
    is_charging: Option<bool>,
    asked: Option<Instant>,
}

pub(crate) struct Parts {
    pub id: String,
    pub origin: String,
    pub model: &'static Model,
    pub link: Link,
    pub wire: Wire,
    pub hid: Arc<dyn HidSystem>,
    pub pace: Pace,
}

impl Unit {
    /// Only asks. The device stays in its own mode, and its owner notices nothing.
    pub fn open(parts: Parts, limit: &Limit) -> DeviceResult<Arc<Self>> {
        let Parts { id, origin, model, link, wire, hid, pace } = parts;
        if logs_in(model, &link) {
            wire.call(limit).login(nonce())?;
        }
        let firmware = Some(crate::version(wire.call(limit).firmware()?));
        let identity = DeviceIdentity { id: id.clone(), name: model.name.into(), firmware, is_tested: model.is_tested };
        let is_by_cable = matches!(link, Link::Cable { .. });
        let shines = model.shines(is_by_cable);
        let (mut layout, mut dpi, mut problem) = (Layout::default(), Vec::new(), None);
        if shines && model.keyboard().is_some() {
            match ask::<1>(&wire, 0x41, limit)? {
                Some([2]) => layout = Layout::Iso,
                // Nobody knows the numbers of their extra keys, so those might stop working.
                Some([3 | 4]) => problem = Some("noCUE does not know all keys of the Japanese and the Brazilian layout yet"),
                _ => {}
            }
        }
        if let Some(mouse) = model.mouse().filter(|_| shines) {
            dpi = find_dpi(mouse, &wire, limit)?;
            if dpi.is_empty() {
                problem = Some("it does not tell its sensitivity, and noCUE must not change that by accident");
            }
        }
        let mut settings = if is_by_cable || model.keyboard().is_none() {
            Settings::read(model, is_by_cable, shines && problem.is_none(), &dpi, &wire, limit)?
        } else if matches!(&link, Link::Radio { receiver, .. } if !matches!(receiver.dongle.list, List::K57)) {
            // Some firmware only answers battery queries. Do not lose those if optional queries time out.
            Settings::wireless_keyboard(model, &wire, &limit.at_most(OWN_TIME))?
        } else {
            Settings::nothing()
        };
        let mut face = Face::new(model, layout);
        if shines && model.mouse().is_some() && problem.is_none() {
            let product = match &link {
                Link::Cable { events: Some(info) } if info.input_len == 65 && info.interface == Some(2) => Some(info.product_id),
                Link::Radio { receiver, child } if child.key.is_some() && receiver.button_reports() => Some(child.product),
                _ => None,
            };
            if product.is_some_and(|pid| wire.supports_tilt(pid))
                && let Err(e) = settings.tilts(&mut face, &wire, &limit.at_most(OWN_TIME))
                && e.fault != Fault::Timeout
            {
                return Err(e);
            }
        }
        if let Link::Radio { child, .. } = &link
            && let Some(allowed) = wire.wireless_keys(child.product)
        {
            face.wireless_keys(allowed);
        }
        let now = Instant::now();
        let state = State {
            settings,
            lock_color: None,
            wireless: None,
            pending_flash: None,
            check_rapid: false,
            calibration: None,
            frame: Vec::new(),
            shown: None,
            is_stale: false,
            flash: None,
            misses: 0,
            shines: false,
            hands: None,
            taken: BTreeSet::new(),
            due: BTreeSet::new(),
            pressed: [0; 20],
            down: Vec::new(),
            events: VecDeque::new(),
            is_sniping: false,
            battery: Battery::default(),
            pinged: now,
            retry: now,
            quiet: now,
            rests: false,
            was_used: false,
        };
        Ok(Arc::new_cyclic(|me| Self {
            id,
            origin,
            model,
            identity,
            face,
            problem,
            link,
            wire,
            hid,
            pace,
            me: me.clone(),
            is_known: Mutex::new(true),
            dpi,
            control: Mutex::new(None),
            is_ours: AtomicBool::new(false),
            has_left: AtomicBool::new(false),
            owes_goodbye: AtomicBool::new(false),
            painting: Mutex::new(()),
            state: Mutex::new(state),
            heard: Condvar::new(),
            jobs: Mutex::new(0),
            is_closed: AtomicBool::new(false),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        crate::lock(&self.state)
    }

    // ---- Who uses it

    /// One user more. False if it is over already.
    pub fn join(&self) -> bool {
        let mut jobs = crate::lock(&self.jobs);
        let is_open = self.is_open();
        *jobs += usize::from(is_open);
        is_open
    }

    /// One user less. The last one says goodbye and closes the connection.
    pub fn leave(&self) {
        let mut jobs = crate::lock(&self.jobs);
        *jobs = jobs.saturating_sub(1);
        if *jobs == 0 {
            self.end();
        }
    }

    fn begin_close(&self) -> bool {
        // A frame must see the disconnect as soon as control is lost. Keep the event queue
        // locked until the last releases are ready for a key reader observing the disconnect.
        let mut state = self.state();
        let first = !self.is_closed.swap(true, SeqCst);
        self.let_go(&mut state);
        first
    }

    pub fn end(&self) {
        if self.begin_close() {
            // Somebody may still be busy with it, and has to come to an end before that.
            let _ = self.settle_even_if_closed(&Limit::time_only(2 * OWN_TIME));
            self.hang_up();
        }
    }

    /// The device is gone, or somewhere else, so there is nobody to say goodbye to.
    pub fn fail(&self) {
        if self.begin_close() {
            self.hang_up();
        }
    }

    fn hang_up(&self) {
        if matches!(self.link, Link::Cable { .. }) {
            self.wire.close();
        }
        // Whoever holds it sees that the connection is closed, and the ear ends together with this object.
        if let Ok(mut control) = self.control.try_lock() {
            *control = None;
        }
        self.heard.notify_all();
    }

    pub fn is_open(&self) -> bool {
        !self.is_closed.load(SeqCst)
    }

    /// A refusal during the first DPI probe must not pin the meter to a permanently
    /// degraded unit. Only retire it when a fresh probe succeeds.
    pub fn dpi_available(&self, limit: &Limit) -> DeviceResult<bool> {
        let Some(mouse) = self.model.mouse().filter(|_| self.problem.is_some() && self.is_open() && self.is_awake()) else {
            return Ok(false);
        };
        Ok(!find_dpi(mouse, self.wire(limit)?, limit)?.is_empty())
    }

    pub fn cable_info(&self) -> Option<&HidInfo> {
        matches!(self.link, Link::Cable { .. }).then(|| self.wire.info())
    }

    /// Revalidate the live runtime before asking it to give up control.
    pub fn confirm_firmware(&self, expected: &str, limit: &Limit) -> DeviceResult<bool> {
        self.check(limit)?;
        self.wire.call(limit).mode()?;
        Ok(crate::version(self.wire.call(limit).firmware()?) == expected)
    }

    fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if !self.is_open() {
            return Err(DeviceError::lost(format!("The {} was disconnected.", self.model.name)));
        }
        if let Link::Radio { receiver, child } = &self.link
            && !receiver.knows(child.number)
        {
            return Err(DeviceError::lost(format!("The {} is switched off or out of reach.", self.model.name)));
        }
        limit.check()
    }

    /// A wireless one may be asleep. That is no error: it wakes up as soon as somebody touches it.
    fn is_awake(&self) -> bool {
        match &self.link {
            Link::Cable { .. } => true,
            Link::Radio { receiver, child } => receiver.is_awake(child.number),
        }
    }

    /// A wireless one that says nothing has probably just fallen asleep. Its receiver will know, and everybody else behind it need not wait.
    fn forgive_silence(&self, result: DeviceResult<()>) -> DeviceResult<()> {
        match (&self.link, result) {
            (Link::Radio { receiver, .. }, Err(e)) if e.fault == Fault::Timeout => {
                receiver.ask_soon();
                self.state().quiet = Instant::now() + self.pace.radio / 10;
                Ok(())
            }
            (_, result) => result,
        }
    }

    fn is_ours(&self) -> bool {
        self.is_ours.load(SeqCst)
    }

    /// For talking to it. The newer ones want to know who that is, and forget it when they sleep.
    fn wire(&self, limit: &Limit) -> DeviceResult<&Wire> {
        let mut is_known = lock_within(&self.is_known, limit)?;
        if !*is_known && logs_in(self.model, &self.link) {
            self.wire.call(limit).login(nonce())?;
        }
        *is_known = true;
        Ok(&self.wire)
    }

    // ---- Who is in control

    /// Which keys have to report, or `None` if the device should look after itself.
    fn wish(&self) -> Option<BTreeSet<Key>> {
        let state = self.state();
        let has_hands = state.hands.is_some_and(|until| Instant::now() < until);
        let taken = if has_hands { self.keys_of(&state.taken) } else { BTreeSet::new() };
        let is_wanted = self.is_open() && !state.rests && (state.shines || !taken.is_empty()) && (has_hands || !self.model.needs_hands());
        is_wanted.then_some(taken)
    }

    fn keys_of(&self, taken: &BTreeSet<usize>) -> BTreeSet<Key> {
        taken.iter().filter_map(|place| self.face.slots.get(*place)).map(|slot| slot.key).collect()
    }

    /// Takes control or gives it back, whichever is right now.
    fn settle(&self, limit: &Limit) -> DeviceResult<()> {
        self.check(limit)?;
        self.settle_even_if_closed(limit)
    }

    fn settle_even_if_closed(&self, limit: &Limit) -> DeviceResult<()> {
        let mut control = lock_within(&self.control, limit)?;
        self.settle_with(&mut control, limit)
    }

    fn settle_with(&self, control: &mut Option<Control>, limit: &Limit) -> DeviceResult<()> {
        if self.has_left.swap(false, SeqCst) {
            stop(control.take());
        }
        let Some(taken) = self.wish() else { return self.give_back(control, limit) };
        if !self.is_awake() || Instant::now() < self.state().quiet {
            return Ok(());
        }
        let map = if let Some(product) = self.radio_board() {
            let allowed = self.wire.wireless_keys(product).ok_or_else(|| self.cannot_hear())?;
            Some(
                taken
                    .iter()
                    .filter_map(|key| match key {
                        Key::Alone(n) if allowed.contains(*n) => Some(*n),
                        _ => None,
                    })
                    .collect(),
            )
        } else {
            keys::map(self.model, &taken)
        };
        match control {
            None => self.take(control, map, limit),
            Some(current) if current.map == map => Ok(()),
            Some(current) => {
                let result = if let Some(product) = self.radio_board() {
                    self.confirm_child(limit)?;
                    self.wire(limit)?.call(limit).wireless_map(
                        product,
                        current.map.as_deref().unwrap_or_default(),
                        map.as_deref().unwrap_or_default(),
                    )
                } else {
                    self.write_map(map.as_deref(), limit)
                };
                if let Err(e) = result {
                    // With half a map, nobody knows which keys work. In its own mode all of them do.
                    let _ = self.give_back(control, &Limit::time_only(OWN_TIME));
                    return Err(e);
                }
                current.map = map;
                Ok(())
            }
        }
    }

    fn take(&self, control: &mut Option<Control>, map: Option<Vec<u8>>, limit: &Limit) -> DeviceResult<()> {
        // First somebody has to listen. Otherwise the buttons would be dead.
        let ear = match &self.link {
            Link::Cable { events } if self.model.has_keys() => {
                let info = events.as_ref().ok_or_else(|| self.cannot_hear())?;
                let connection = self.hid.open(info).map_err(|e| if e.is_lost() { e } else { self.cannot_hear() })?;
                if connection.info() != info {
                    connection.close();
                    return Err(self.cannot_hear());
                }
                Some(Ear::start(connection, self.me.clone() as Weak<dyn Listener>)?)
            }
            Link::Cable { .. } => None,
            Link::Radio { receiver, .. } => {
                if !receiver.can_hear() {
                    return Err(self.cannot_hear());
                }
                if let Some(product) = self.radio_board() {
                    self.confirm_child(limit)?;
                    if self.wire.wireless_keys(product).is_none() || !matches!(ask::<1>(self.wire(limit)?, 0x41, limit)?, Some([1 | 2])) {
                        return Err(DeviceError::not_allowed("This wireless keyboard layout cannot be remapped."));
                    }
                }
                receiver.take(limit)?;
                None
            }
        };
        let new = Control { ear, map };
        if let Err(e) = self.set_up(new.map.as_deref(), limit) {
            // It may have changed its mode although its answer got lost. A verified
            // replacement, however, must never receive the old occupant's handback.
            if !e.is_lost() {
                let _ = self.say_goodbye(&Limit::time_only(OWN_TIME));
            }
            stop(Some(new));
            return Err(e);
        }
        {
            let mut state = self.state();
            (state.shown, state.misses, state.pressed, state.pinged) = (None, 0, [0; 20], Instant::now());
            state.was_used = false;
            state.calibration = self.calibration_for(&state.settings);
            // Somebody may have asked for a picture before there were any hands.
            state.is_stale = !state.frame.is_empty();
        }
        *control = Some(new);
        self.owes_goodbye.store(false, SeqCst);
        self.is_ours.store(true, SeqCst);
        Ok(())
    }

    fn cannot_hear(&self) -> DeviceError {
        let name = self.model.name;
        DeviceError::bad_reply(format!(
            "noCUE cannot hear the buttons of the {name}, so it leaves its lights alone. Close other control software."
        ))
    }

    fn radio_board(&self) -> Option<u16> {
        let Link::Radio { child, .. } = &self.link else { return None };
        self.model.keyboard().map(|_| child.product)
    }

    fn confirm_child(&self, limit: &Limit) -> DeviceResult<()> {
        let Link::Radio { receiver, child } = &self.link else {
            return Err(DeviceError::not_allowed("Connect the wireless device first."));
        };
        receiver.confirm_child(child, limit).inspect_err(|e| {
            if e.is_lost() {
                self.fail();
            }
        })
    }

    fn set_up(&self, map: Option<&[u8]>, limit: &Limit) -> DeviceResult<()> {
        let wire = self.wire(limit)?;
        if let Some(product) = self.radio_board() {
            let allowed = wire.wireless_keys(product).ok_or_else(|| self.cannot_hear())?;
            wire.call(limit).software(allowed.mode)?;
            wire.call(limit).wireless_map(product, &[], map.unwrap_or_default())?;
            if matches!(product, 0x1bab | 0x2b04) {
                let query = limit.at_most(OWN_TIME);
                let wanted = self.state().lock_color;
                let color = || -> DeviceResult<[u8; 3]> {
                    let current = wire.call(&query).wireless_lock_color(product, None)?;
                    if let Some(wanted) = wanted.filter(|wanted| *wanted != current) {
                        self.confirm_child(&query)?;
                        wire.call(&query).wireless_lock_color(product, Some((current, wanted)))?;
                    }
                    Ok(current)
                };
                let rgb = match color() {
                    Err(e) if matches!(e.fault, Fault::BadReply | Fault::Timeout) => None,
                    result => Some(result?),
                };
                let mut state = self.state();
                state.settings.lock_color(rgb);
                if rgb.is_some()
                    && let Some([r, g, b]) = wanted
                {
                    state.settings.remember(settings::WIRELESS_LOCK_COLOR, OptionValue::Color(Rgb::new(r, g, b)));
                }
            }
            return Ok(());
        }
        // Until now its own keys have changed these. The other mode may have another idea of them.
        let mut found = Vec::new();
        for id in [BRIGHTNESS, LOCKED] {
            let register = self.state().settings.find(id).and_then(|item| item.register);
            if let Some(register) = register
                && let Some(value) = settings::read(register, wire, limit)?
            {
                self.state().settings.remember(id, value.clone());
                found.push((register, value));
            }
        }
        wire.call(limit).software(SoftwareMode::Normal)?;
        // At once: until then nobody knows which buttons work.
        self.write_map(map, limit)?;
        for (register, value) in found {
            if settings::read(register, wire, limit)?.as_ref() != Some(&value) {
                accept_no(settings::write(register, &value, wire, limit))?;
            }
        }
        self.write_due(limit)?;
        if matches!(wire.info().product_id, 0x1BC0 | 0x2B14 | 0x2B31 | 0x2B0E) && matches!(self.link, Link::Cable { .. }) {
            let query = limit.at_most(OWN_TIME);
            let points = match wire.call(&query).actuation() {
                Err(e) if matches!(e.fault, Fault::BadReply | Fault::Timeout) => Vec::new(),
                result => result?,
            };
            let rapid = if points.is_empty() {
                None
            } else {
                match wire.call(&query).rapid_trigger() {
                    Err(e) if matches!(e.fault, Fault::BadReply | Fault::Timeout) => None,
                    result => result?,
                }
            };
            let mut state = self.state();
            state.settings.actuation(points, &self.face.lights);
            state.settings.rapid(rapid);
        }
        self.apply_dpi(limit)
    }

    /// What the user has set while it slept.
    fn write_due(&self, limit: &Limit) -> DeviceResult<()> {
        let due: Vec<_> = self.state().due.iter().cloned().collect();
        for id in due {
            let item = self.state().settings.find(&id).cloned();
            if let Some((register, item)) = item.and_then(|item| Some((item.register?, item))) {
                accept_no(settings::write(register, &item.option.value, self.wire(limit)?, limit))?;
            }
            self.state().due.remove(&id);
        }
        Ok(())
    }

    fn write_map(&self, map: Option<&[u8]>, limit: &Limit) -> DeviceResult<()> {
        let Some(map) = map else { return Ok(()) };
        let handle = self.model.keyboard().map_or(Handle::One, |keyboard| keyboard.map.handle);
        self.wire.call(limit).passing(File::BUTTONS.on(handle), map)
    }

    fn give_back(&self, control: &mut Option<Control>, limit: &Limit) -> DeviceResult<()> {
        if control.is_none() && !self.owes_goodbye.load(SeqCst) {
            return Ok(());
        }
        self.end_calibration(limit);
        let present = match &self.link {
            Link::Cable { .. } => true,
            Link::Radio { receiver, child } => receiver.connected(child),
        };
        if !present && control.is_some() {
            self.owes_goodbye.store(true, SeqCst);
        }
        if present
            && let Some(product) = self.radio_board()
            && let Link::Radio { receiver, child } = &self.link
        {
            // Reserve time for the mode change. Never write a map to an unconfirmed pairing.
            let check = limit.at_most(limit.remaining() / 3);
            for rest in (1..=2).rev() {
                match receiver.confirm_pairing(child, &check.at_most(check.remaining() / rest)) {
                    Ok(()) => {
                        let restore = limit.at_most(limit.remaining() / 3);
                        if let Some(map) = control.as_ref().and_then(|c| c.map.as_deref()).filter(|m| !m.is_empty()) {
                            let _ = self.wire.call(&restore).wireless_map(product, map, &[]);
                        }
                        break;
                    }
                    Err(e) if matches!(e.fault, Fault::Timeout | Fault::BadReply) => {}
                    Err(e) => {
                        if e.is_lost() {
                            self.fail();
                        }
                        return Err(e);
                    }
                }
            }
        }
        let result = if present {
            self.wire(limit).and_then(|_| self.say_goodbye(limit)).inspect(|()| self.owes_goodbye.store(false, SeqCst))
        } else {
            Ok(())
        };
        if self.is_open() && result.as_ref().is_err_and(|e| !e.is_lost()) {
            // Then its keys still need somebody. The next one who looks tries again.
            return result;
        }
        self.let_go(&mut self.state());
        stop(control.take());
        result
    }

    fn say_goodbye(&self, limit: &Limit) -> DeviceResult<()> {
        let mut result = Ok(());
        for rest in (1..=3).rev() {
            result = self.wire.call(&limit.at_most(limit.remaining() / rest)).set_mode(DeviceMode::Onboard);
            if result.as_ref().map_or_else(DeviceError::is_lost, |()| true) {
                break;
            }
        }
        result
    }

    /// Whoever holds a key for us has to let go of it.
    fn let_go(&self, state: &mut State) {
        self.is_ours.store(false, SeqCst);
        state.settings.actuation(Vec::new(), &[]);
        state.check_rapid = false;
        state.settings.rapid(None);
        state.settings.lock_color(None);
        (state.shown, state.flash, state.is_sniping, state.pressed) = (None, None, false, [0; 20]);
        for (_, key, reported) in std::mem::take(&mut state.down) {
            if reported {
                state.push(KeyEvent { key, change: KeyChange::Up });
            }
        }
        self.heard.notify_all();
    }

    pub fn link_changed(&self) {
        if self.radio_board().is_some() {
            self.state().battery.asked = None;
        }
        if self.is_ours() {
            self.owes_goodbye.store(true, SeqCst);
        }
        self.forget();
    }

    fn forget(&self) {
        *crate::lock(&self.is_known) = false;
        self.has_left.store(true, SeqCst);
        let mut state = self.state();
        state.rests = false;
        self.let_go(&mut state);
    }

    // ---- Lights

    pub fn show(&self, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        self.check(limit)?;
        let count = self.face.lights.len();
        if frame.len() != count {
            return Err(DeviceError::not_allowed(format!("The {} has {count} lights, not {}.", self.model.name, frame.len())));
        }
        {
            let mut state = self.state();
            state.shines = true;
            frame.clone_into(&mut state.frame);
        }
        self.forgive_silence(self.settle(limit))?;
        self.paint(limit)?;
        if !self.is_open() {
            return Err(DeviceError::lost(format!("The {} was disconnected.", self.model.name)));
        }
        if !self.model.has_keys() {
            // Nobody listens to it, so nobody else does this.
            self.look_around();
        }
        Ok(())
    }

    pub fn go_dark(&self, limit: &Limit) -> DeviceResult<()> {
        self.state().shines = false;
        self.settle(limit)
    }

    fn paint(&self, limit: &Limit) -> DeviceResult<()> {
        if self.radio_board().is_some() || !self.is_ours() || !self.is_awake() {
            return Ok(());
        }
        // The thread that listens paints as well. Whoever comes second usually finds that there is nothing left to do.
        let _turn = match lock_within(&self.painting, limit) {
            Err(e) if e.fault == Fault::Timeout => return Ok(()),
            turn => turn?,
        };
        let data = {
            let mut state = self.state();
            state.is_stale = Instant::now() < state.quiet;
            if state.is_stale {
                return Ok(());
            }
            let data = encode(self.model.paint, &self.compose(&state));
            // The same picture again costs a wireless mouse its battery, and nobody would see it.
            if state.shown.as_ref().is_some_and(|(shown, since)| *shown == data && since.elapsed() < self.pace.repeat) {
                return Ok(());
            }
            data
        };
        match self.wire.frame(self.model.paint.file, &data, limit) {
            Ok(is_complete) => {
                let mut state = self.state();
                state.misses = 0;
                if is_complete {
                    state.shown = Some((data, Instant::now()));
                } else {
                    state.is_stale = true;
                }
                Ok(())
            }
            Err(e) if matches!(e.fault, Fault::ConnectionLost | Fault::Stopped) => Err(e),
            Err(e) if e.fault == Fault::Timeout && matches!(self.link, Link::Radio { .. }) => {
                self.state().is_stale = true;
                self.forgive_silence(Err(e))
            }
            Err(e) => {
                let misses = {
                    let mut state = self.state();
                    state.misses += 1;
                    state.misses
                };
                if self.wire.call(limit).mode().is_ok_and(|mode| mode == DeviceMode::Onboard) {
                    self.forget();
                }
                if misses < MISSES { Ok(()) } else { Err(e) }
            }
        }
    }

    /// A colour for each light, in the order of the device.
    fn compose(&self, state: &State) -> Vec<Rgb> {
        let mut colors = vec![Rgb::BLACK; self.model.paint.lights.into()];
        let mut set = |light: u8, color: Rgb| {
            if let Some(place) = colors.get_mut(usize::from(light)) {
                *place = color;
            }
        };
        let flash = state.flash.filter(|(_, until)| Instant::now() < *until).map(|(color, _)| color);
        for (light, color) in self.face.lights.iter().zip(&state.frame) {
            set(*light, flash.unwrap_or(*color));
        }
        if let Some(mouse) = self.model.mouse()
            && state.settings.is_on(DPI_LIGHT) == Some(true)
        {
            match mouse.step_light {
                StepLight::Color(light) => set(light, self.step_color(state)),
                StepLight::Row(lights) => {
                    let steps = state.settings.dpi_steps();
                    let is_on = if state.is_sniping { [true; 3] } else { row(self.step_now(state).unwrap_or(0), steps.len()) };
                    let color =
                        if state.is_sniping { self.step_color(state) } else { state.settings.color(DPI_COLOR).unwrap_or(Rgb::WHITE) };
                    for (light, is_on) in lights.into_iter().zip(is_on) {
                        set(light, if is_on { color } else { Rgb::BLACK });
                    }
                }
                StepLight::Flash => {}
            }
        }
        if self.model.level().is_none() {
            let percent = state.settings.number(BRIGHTNESS).unwrap_or(100);
            colors.iter_mut().for_each(|color| *color = color.scale(f64::from(percent) / 100.0));
        }
        if let Some(keyboard) = self.model.keyboard()
            && state.settings.is_on(LOCKED) == Some(true)
        {
            for &(light, color) in keyboard.locked {
                if let Some(place) = colors.get_mut(usize::from(light)) {
                    *place = state.settings.color(settings::lock_light(light).0).unwrap_or(color);
                }
            }
        }
        colors
    }

    fn step_color(&self, state: &State) -> Rgb {
        if state.is_sniping {
            return state.settings.color(settings::SNIPER_LIGHT).unwrap_or(SNIPER_COLOR);
        }
        self.step_now(state).and_then(|step| state.settings.color(&format!("dpi.{}.color", step + 1))).unwrap_or(Rgb::WHITE)
    }

    // ---- Keys

    fn is_reported(&self, state: &State, key: usize) -> bool {
        let by_hand = self.face.slots.get(key).is_some_and(|slot| matches!(slot.job, Some(Job::Press(_))));
        by_hand || state.taken.contains(&key) && state.hands.is_some_and(|until| Instant::now() < until)
    }

    pub fn heard(&self, heard: Heard) {
        match heard {
            Heard::Changed { property: 0x0F, value } => self.state().battery.level = level(u16::from_le_bytes(value)),
            Heard::Changed { property: 0x10, value: [code, _] } => self.state().battery.is_charging = charging(code),
            Heard::Changed { property: 0xe1, .. } if self.is_ours() && self.wire.info().product_id == 0x2b0e => {
                let mut state = self.state();
                state.check_rapid = state.settings.has_actuation();
            }
            Heard::Changed { property: 0x02 | 0x0d | 0x0e | 0x44 | 0x4a | 0xc4 | 0xfb | 0xfc | 0xfe | 0xff, .. }
                if self.radio_board().is_some() =>
            {
                // Treat an event as a hint. Only a successful register read can update the saved setting.
                self.state().battery.asked = None;
            }
            Heard::Changed { .. } => {}
            _ if !self.is_ours() => {}
            Heard::Turned(steps) => self.turned(steps),
            Heard::Tilted(tilt) => {
                // A tilt has no matching release report. Only send complete clicks to the active session.
                let mut state = self.state();
                if state.settings.is_on(tilt.key().0) == Some(true)
                    && let Some(key) = self.face.slots.iter().position(|slot| slot.key == Key::Tilt(tilt))
                    && self.is_reported(&state, key)
                {
                    state.push(KeyEvent { key, change: KeyChange::Clicked });
                    self.heard.notify_all();
                }
            }
            Heard::Keys(pressed) => self.pressed(pressed),
        }
    }

    fn turned(&self, steps: i8) {
        let wanted = if steps < 0 { Key::DialLeft } else { Key::DialRight };
        let Some(key) = self.face.slots.iter().position(|slot| slot.key == wanted) else { return };
        let mut state = self.state();
        for _ in 0..steps.unsigned_abs().min(8) {
            state.push(KeyEvent { key, change: KeyChange::Clicked });
        }
        self.heard.notify_all();
    }

    fn pressed(&self, mut now: Pressed) {
        if let Body::Mouse(mouse) = &self.model.body {
            // Whatever stands behind the last button is not a button.
            for number in mouse.buttons.len()..160 {
                set_bit(&mut now, number, false);
            }
        }
        let mut duties = Vec::new();
        {
            let mut state = self.state();
            let before = std::mem::replace(&mut state.pressed, now);
            for number in (0..160u8).filter(|number| bit(&before, *number) != bit(&now, *number)) {
                if bit(&now, number) {
                    let with_fn = bit(&now, FN).then_some(Key::WithFn(number));
                    let find = |key| self.face.slots.iter().position(|slot| slot.key == key);
                    if let Some(key) = with_fn.and_then(find).or_else(|| find(Key::Alone(number))) {
                        // Only remember reported extra keys. A wake or a change of map can lose the physical release.
                        let reported = self.is_reported(&state, key);
                        if self.radio_board().is_some() && !reported {
                            continue;
                        }
                        state.down.push((number, key, reported));
                        self.report(&mut state, key, reported, KeyChange::Down, &mut duties);
                    }
                } else {
                    let (up, still): (Vec<_>, Vec<_>) = std::mem::take(&mut state.down).into_iter().partition(|(down, ..)| *down == number);
                    state.down = still;
                    for (_, key, reported) in up {
                        self.report(&mut state, key, reported, KeyChange::Up, &mut duties);
                    }
                }
            }
        }
        for (duty, is_down) in duties {
            let limit = Limit::time_only(OWN_TIME);
            // If it fails, the user presses once more.
            let _ = self.do_it(duty, is_down, &limit);
            let _ = self.paint(&limit);
        }
    }

    fn report(&self, state: &mut State, key: usize, reported: bool, change: KeyChange, duties: &mut Vec<(Duty, bool)>) {
        if reported {
            state.push(KeyEvent { key, change });
            self.heard.notify_all();
        } else if let Some(Job::Own(duty)) = self.face.slots.get(key).and_then(|slot| slot.job) {
            duties.push((duty, change == KeyChange::Down));
        }
    }

    fn do_it(&self, duty: Duty, is_down: bool, limit: &Limit) -> DeviceResult<()> {
        match duty {
            Duty::Sniper => {
                self.state().is_sniping = is_down;
                self.apply_dpi(limit)
            }
            _ if !is_down => Ok(()),
            Duty::NextDpi | Duty::MoreDpi | Duty::LessDpi => self.step_dpi(duty, limit),
            Duty::Brightness | Duty::Brighter | Duty::Darker => self.step_brightness(duty, limit),
            Duty::Lock => self.toggle_lock(limit),
        }
    }

    pub fn take_keys(&self, ids: &BTreeSet<String>, limit: &Limit) -> DeviceResult<()> {
        self.check(limit)?;
        let find = |id: &String| {
            let place = self.face.keys.iter().position(|key| key.id == *id);
            place.ok_or_else(|| {
                DeviceError::not_allowed(format!("The {} does not have such a key, or it has to stay as it is.", self.model.name))
            })
        };
        let taken = ids.iter().map(find).collect::<DeviceResult<_>>()?;
        {
            let mut state = self.state();
            state.taken = taken;
            if self.radio_board().is_some() {
                for held @ (_, key, _) in std::mem::take(&mut state.down) {
                    if self.is_reported(&state, key) {
                        state.down.push(held);
                    } else {
                        state.push(KeyEvent { key, change: KeyChange::Up });
                        self.heard.notify_all();
                    }
                }
            }
        }
        self.forgive_silence(self.settle(limit))
    }

    /// Whoever calls this can press keys. That is what a device with a dial waits for.
    pub fn next_key(&self, is_over: &AtomicBool, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        let mut is_settled = false;
        loop {
            {
                let mut state = self.state();
                state.hands = Some(Instant::now() + self.pace.hands);
                if let Some(event) = state.events.pop_front() {
                    return Ok(Some(event));
                }
            }
            let result = self.check(limit).and_then(|()| if is_settled { Ok(()) } else { self.forgive_silence(self.settle(limit)) });
            // Only once, at the beginning: later there may not be enough time for it.
            is_settled = true;
            match result {
                Err(e) if e.fault == Fault::Timeout => {}
                // First everything that has happened until then.
                Err(e) if e.is_lost() => return self.state().events.pop_front().map(Some).ok_or(e),
                result => result?,
            }
            if is_over.load(SeqCst) || limit.remaining().is_zero() {
                return Ok(None);
            }
            let state = self.state();
            if state.events.is_empty() && self.is_open() {
                let pause = limit.remaining().min(Duration::from_millis(100));
                drop(self.heard.wait_timeout(state, pause).unwrap_or_else(PoisonError::into_inner));
            }
        }
    }

    /// Nobody waits any more.
    pub fn wake(&self) {
        self.heard.notify_all();
    }

    pub fn drop_keys(&self, limit: &Limit) {
        {
            let mut state = self.state();
            state.taken.clear();
            state.hands = None;
            state.events.clear();
        }
        let _ = self.settle(limit);
    }

    // ---- What the keys would have done

    /// Counted from 0. `None` for a sensitivity that is none of the steps.
    fn step_now(&self, state: &State) -> Option<usize> {
        let steps = state.settings.dpi_steps();
        match state.settings.choice(DPI_STEP)? {
            OWN => steps.iter().position(|step| Some(*step) == self.dpi.first().map(|(_, value)| *value)),
            step => step.parse::<usize>().ok()?.checked_sub(1).filter(|step| *step < steps.len()),
        }
    }

    fn step_dpi(&self, duty: Duty, limit: &Limit) -> DeviceResult<()> {
        {
            let mut state = self.state();
            let steps = state.settings.dpi_steps();
            let last = steps.len().saturating_sub(1);
            let own = self.dpi.first().map_or(0, |(_, value)| *value);
            let step = match (self.step_now(&state), duty) {
                (Some(step), Duty::NextDpi) => Some(if step >= last { 0 } else { step + 1 }),
                (Some(step), Duty::MoreDpi) => Some((step + 1).min(last)),
                (Some(step), _) => Some(step.saturating_sub(1)),
                (None, Duty::NextDpi) => Some(steps.iter().position(|step| *step > own).unwrap_or(0)),
                (None, Duty::MoreDpi) => steps.iter().position(|step| *step > own),
                (None, _) => steps.iter().rposition(|step| *step < own),
            };
            let Some(step) = step.filter(|step| *step <= last) else { return Ok(()) };
            state.settings.remember(DPI_STEP, OptionValue::Choice((step + 1).to_string()));
            if self.model.mouse().is_some_and(|mouse| matches!(mouse.step_light, StepLight::Flash))
                && state.settings.is_on(DPI_LIGHT) == Some(true)
            {
                state.flash = Some((self.step_color(&state), Instant::now() + self.pace.flash));
            }
            state.is_stale = true;
        }
        self.apply_dpi(limit)
    }

    /// The step in use, or what the mouse had when noCUE came.
    fn apply_dpi(&self, limit: &Limit) -> DeviceResult<()> {
        if self.dpi.is_empty() {
            return Ok(());
        }
        let (wanted, vertical) = {
            let state = self.state();
            let steps = state.settings.dpi_steps();
            let sniper = state.settings.number(SNIPER).and_then(|value| u16::try_from(value).ok()).filter(|_| state.is_sniping);
            let is_own = state.settings.choice(DPI_STEP).is_none_or(|step| step == OWN);
            let step = self.step_now(&state).filter(|_| !is_own && sniper.is_none());
            let vertical = step
                .filter(|_| state.settings.is_on(settings::SEPARATE) == Some(true))
                .and_then(|n| state.settings.number(&format!("dpi.y.{}", n + 1)))
                .and_then(|value| u16::try_from(value).ok());
            (sniper.or_else(|| step.and_then(|n| steps.get(n).copied())), vertical)
        };
        let wire = self.wire(limit)?;
        for &(register, own) in &self.dpi {
            let value = if register == 0x22 { vertical.or(wanted) } else { wanted };
            keep(wire, register.into(), value.unwrap_or(own).to_le_bytes(), limit)?;
        }
        Ok(())
    }

    fn step_brightness(&self, duty: Duty, limit: &Limit) -> DeviceResult<()> {
        let (value, register) = {
            let state = self.state();
            let Some(item) = state.settings.find(BRIGHTNESS) else { return Ok(()) };
            let (now, step, most) = match (&item.option.value, item.register) {
                (OptionValue::Number(percent), _) => (*percent, LEVEL_STEP, 100),
                (OptionValue::Choice(level), Some(Register::Steps(most))) => (level.parse().unwrap_or(0), 1, i32::from(most)),
                _ => return Ok(()),
            };
            let next = match duty {
                Duty::Darker => now - step,
                Duty::Brightness if now >= most => 0,
                _ => now + step,
            };
            let next = next.clamp(0, most);
            let value = if matches!(item.option.value, OptionValue::Number(_)) {
                OptionValue::Number(next)
            } else {
                OptionValue::Choice(next.to_string())
            };
            (value, item.register)
        };
        if let Some(register) = register {
            settings::write(register, &value, self.wire(limit)?, limit)?;
        }
        let mut state = self.state();
        state.settings.remember(BRIGHTNESS, value);
        state.is_stale = true;
        Ok(())
    }

    fn toggle_lock(&self, limit: &Limit) -> DeviceResult<()> {
        let (is_on, locks_nothing) = {
            let state = self.state();
            let Some(is_on) = state.settings.is_on(LOCKED) else { return Ok(()) };
            let what = ["lock.windows", "lock.alttab", "lock.altf4", "lock.shifttab"];
            (!is_on, what.iter().all(|id| state.settings.is_on(id) != Some(true)))
        };
        let wire = self.wire(limit)?;
        if is_on && locks_nothing {
            // The key would do nothing at all.
            settings::write(Register::Bit(0x4A, 1), &OptionValue::Switch(true), wire, limit)?;
            self.state().settings.remember("lock.windows", OptionValue::Switch(true));
        }
        settings::write(Register::Switch(0x45), &OptionValue::Switch(is_on), wire, limit)?;
        let mut state = self.state();
        state.settings.remember(LOCKED, OptionValue::Switch(is_on));
        state.is_stale = true;
        Ok(())
    }

    // ---- Options

    pub fn remember_wireless(&self, wanted: &Options, restored: &Arc<crate::Restores>) {
        if self.radio_board().is_none() || !matches!(&self.link, Link::Radio { child, .. } if child.key.is_some()) {
            return;
        }
        let mut state = self.state();
        if let Some(OptionValue::Color(rgb)) = wanted.get(settings::WIRELESS_LOCK_COLOR) {
            state.lock_color = Some([rgb.r, rgb.g, rgb.b]);
        }
        let missing: Options = wanted
            .iter()
            .filter(|(id, _)| id.starts_with("wireless.") && *id != settings::WIRELESS_LOCK_COLOR && state.settings.find(id).is_none())
            .map(|(id, value)| (id.clone(), value.clone()))
            .collect();
        state.wireless = (!missing.is_empty()).then(|| (missing, restored.clone()));
    }

    pub fn options(&self) -> Vec<DeviceOption> {
        let state = self.state();
        let mut options = state.settings.list();
        if self.is_ours()
            && let Some(calibration) = &state.calibration
        {
            options.push(calibration.option());
        }
        options
    }

    pub fn set_option(&self, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        self.check(limit)?;
        if id == CALIBRATION {
            return self.calibrate(value, limit);
        }
        let item = self.state().settings.find(id).cloned();
        let Some(item) = item.filter(|item| id != LOCKED && item.option.kind.fits(value)) else {
            return Err(DeviceError::not_allowed(format!("The {} does not have that setting, or not that value.", self.model.name)));
        };
        if id == settings::WIRELESS_LOCK_COLOR {
            let _control = lock_within(&self.control, limit)?;
            let (Some(product), OptionValue::Color(old), OptionValue::Color(new)) = (self.radio_board(), item.option.value, value) else {
                return Err(DeviceError::not_allowed("Choose a lock button colour."));
            };
            if !self.is_ours() || !self.is_awake() || self.state().settings.find(id).is_none() {
                return Err(DeviceError::not_allowed("Wake the keyboard and resume key control first."));
            }
            self.confirm_child(limit)?;
            self.wire(limit)?.call(limit).wireless_lock_color(product, Some(([old.r, old.g, old.b], [new.r, new.g, new.b])))?;
            let mut state = self.state();
            state.lock_color = Some([new.r, new.g, new.b]);
            state.settings.remember(id, value.clone());
            return Ok(());
        }
        if id.starts_with("actuation.") || id.starts_with("rapid.") {
            let _control = lock_within(&self.control, limit)?;
            if !self.is_ours() || self.state().settings.find(id).is_none() {
                return Err(DeviceError::not_allowed("Start keyboard control and try again."));
            }
            let mut call = self.wire(limit)?.call(limit);
            if let Some((key, edit)) = item.key_edit(value) {
                let points = call.edit_actuation(key, edit)?;
                self.state().settings.actuation(points, &self.face.lights);
            } else if let Some(edit) = item.rapid_edit(value) {
                let rapid = call.edit_rapid_trigger(edit)?;
                self.state().settings.rapid(Some(rapid));
            } else {
                return Err(DeviceError::not_allowed("Choose a valid actuation point."));
            }
            return Ok(());
        }
        if let Some(register) = item.register {
            if matches!(register, Register::FlashKey(..)) {
                let _control = lock_within(&self.control, limit)?;
                self.cancel_pending(id);
                return self.flash_key(id, register, value, limit);
            }
            if let Register::Tilt(address) = register {
                let _control = lock_within(&self.control, limit)?;
                if !self.is_awake() {
                    return Err(DeviceError::not_allowed("Wake the mouse and try again."));
                }
                let product = match &self.link {
                    Link::Cable { .. } => self.wire.info().product_id,
                    Link::Radio { child, .. } => {
                        self.confirm_child(limit)?;
                        child.product
                    }
                };
                let old = settings::tilt_byte(&item.option.value)?;
                self.wire(limit)?.call(limit).edit_tilt(product, address, old, settings::tilt_byte(value)?)?;
                self.state().settings.remember(id, value.clone());
                return Ok(());
            }
            if self.model.keyboard().is_some() && matches!(self.link, Link::Radio { .. }) {
                // Never queue a keyboard setting for an unverified wake or key session.
                if !self.is_awake() {
                    return Err(DeviceError::not_allowed("Wake the keyboard and try again."));
                }
                let _control = lock_within(&self.control, limit)?;
                self.cancel_pending(id);
                return self.change_wireless(id, register, value, limit);
            }
            // Power and hardware brightness require immediate confirmation, even on the radio.
            let confirm_now = matches!(register, Register::MouseBrightness | Register::Switch(0x0B | 0xD7));
            let awake = self.is_awake();
            if confirm_now && !awake {
                return Err(DeviceError::not_allowed("Wake the mouse and try again."));
            }
            let is_written = awake
                && match self.write(register, value, limit) {
                    Err(e) if !confirm_now && e.fault == Fault::Timeout && matches!(self.link, Link::Radio { .. }) => {
                        self.forgive_silence(Err(e))?;
                        false
                    }
                    result => result.map(|()| true)?,
                };
            let mut state = self.state();
            if is_written {
                state.due.remove(id);
            } else {
                state.due.insert(id.into());
            }
        }
        {
            let mut state = self.state();
            state.settings.remember(id, value.clone());
            state.is_stale = true;
        }
        if id.starts_with("dpi.") && !matches!(value, OptionValue::Color(_)) && id != DPI_LIGHT && self.is_ours() && self.is_awake() {
            self.apply_dpi(limit)?;
        }
        self.paint(limit)
    }

    fn cancel_pending(&self, id: &str) {
        if let Some((pending, _)) = &mut self.state().wireless {
            pending.remove(id);
        }
    }

    // The caller holds control across the read, write and confirmation.
    fn change_wireless(&self, id: &str, register: Register, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let wire = self.wire(limit)?;
        settings::write(register, value, wire, limit)?;
        if settings::read(register, wire, limit)?.as_ref() != Some(value) {
            return Err(DeviceError::bad_reply("The keyboard did not confirm that setting."));
        }
        self.state().settings.remember(id, value.clone());
        Ok(())
    }

    // The two fields are edited separately. A collision can be a valid intermediate
    // choice. Only complete it after the other key has actually changed on the keyboard.
    fn flash_key(&self, id: &str, register: Register, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let write = |register, value: &OptionValue| {
            if self.radio_board().is_some() {
                if !self.is_awake() {
                    return Err(DeviceError::not_allowed("Wake the keyboard and try again."));
                }
                self.confirm_child(limit)?;
            }
            settings::write(register, value, self.wire(limit)?, limit)
        };
        {
            let mut state = self.state();
            if state.pending_flash.as_ref().is_some_and(|(key, ..)| key == id) {
                state.pending_flash = None;
            }
        }
        if let Err(e) = write(register, value) {
            // An invalid value, failed read or unverified pairing is never deferred.
            if e.fault == Fault::NotAllowed && self.is_awake() && self.state().settings.flash_collision(register, value) {
                self.state().pending_flash = Some((id.into(), register, value.clone()));
            }
            return Err(e);
        }
        let pending = {
            let mut state = self.state();
            state.settings.remember(id, value.clone());
            state.pending_flash.take()
        };
        if let Some((other, register, wanted)) = pending
            && wanted != *value
        {
            write(register, &wanted)?;
            self.state().settings.remember(&other, wanted);
        }
        Ok(())
    }

    /// In its own mode a device may refuse. Then it is in software mode for just as long as that takes, with every key still its own.
    fn write(&self, register: Register, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let control = lock_within(&self.control, limit)?;
        if matches!(register, Register::Code(0x01 | 0x06, _)) && self.calibrating() {
            return Err(DeviceError::not_allowed("Finish or cancel calibration first."));
        }
        let wire = self.wire(limit)?;
        let result = settings::write(register, value, wire, limit);
        if control.is_some()
            || matches!(register, Register::FlashKey(..) | Register::Switch(0x0B | 0xD7) | Register::MouseBrightness)
            || !self.model.shines(matches!(self.link, Link::Cable { .. }))
            || !result.as_ref().is_err_and(|e| e.fault == Fault::BadReply)
        {
            return result;
        }
        let result = wire.call(limit).software(SoftwareMode::Normal);
        let result = result.and_then(|()| self.write_map(keys::map(self.model, &BTreeSet::new()).as_deref(), limit));
        let result = result.and_then(|()| settings::write(register, value, wire, limit));
        let goodbye = self.say_goodbye(&Limit::time_only(OWN_TIME));
        result.and(goodbye)
    }

    // ---- Battery

    fn refresh_keyboard(&self, limit: &Limit) -> DeviceResult<()> {
        if self.radio_board().is_none() || matches!(&self.link, Link::Radio { receiver, .. } if matches!(receiver.dongle.list, List::K57)) {
            return Ok(());
        }
        let _control = lock_within(&self.control, limit)?;
        let fresh = Settings::wireless_keyboard(self.model, self.wire(limit)?, limit)?;
        let changes = {
            let mut state = self.state();
            let confirmed = state.settings.refresh_keyboard(fresh);
            let Some((pending, restored)) = &mut state.wireless else { return Ok(()) };
            let mut changes = Vec::new();
            for item in confirmed {
                let option = item.option;
                let Some(value) = pending.get(&option.id) else { continue };
                if *value == option.value || !option.kind.fits(value) {
                    pending.remove(&option.id);
                } else if let Some(register) = item.register {
                    changes.push((option.id, register, value.clone(), restored.clone()));
                }
            }
            changes
        };
        for (id, register, value, restored) in changes {
            // Only previously unseen settings are pending. Lost confirmations
            // remain pending for another bounded poll, never a blind replay.
            if !self.is_awake() {
                break;
            }
            self.confirm_child(limit)?;
            if restored.may_restore(&self.id, &id) {
                let result = if matches!(register, Register::FlashKey(..)) {
                    self.flash_key(&id, register, &value, limit)
                } else {
                    self.change_wireless(&id, register, &value, limit)
                };
                accept_no(result)?;
            }
            self.cancel_pending(&id);
        }
        Ok(())
    }

    pub fn battery(&self, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        self.check(limit)?;
        let is_due = self.state().battery.asked.is_none_or(|asked| asked.elapsed() >= self.pace.battery);
        if is_due && self.is_awake() {
            let answer = self.wire(limit).and_then(|wire| Ok((ask::<2>(wire, 0x0F, limit)?, ask::<1>(wire, 0x10, limit)?)));
            match answer {
                Ok((value, code)) => {
                    let mut state = self.state();
                    state.battery.level = value.and_then(|value| level(u16::from_le_bytes(value)));
                    state.battery.is_charging = code.and_then(|[code]| charging(code));
                    state.battery.asked = Some(Instant::now());
                    drop(state);
                    if let Err(e) = self.refresh_keyboard(&limit.at_most(OWN_TIME))
                        && !matches!(e.fault, Fault::BadReply | Fault::Timeout | Fault::NotAllowed)
                    {
                        return Err(e);
                    }
                }
                Err(e) => {
                    self.forgive_silence(Err(e))?;
                    self.state().battery.asked = Some(Instant::now());
                }
            }
        }
        let state = self.state();
        let one = |id: &str, name: &str, kind, value| Measured { id: id.into(), name: name.into(), kind, value };
        let level = state.battery.level.map(|level| one("battery", "Battery", SensorKind::Battery, f64::from(level) / 10.0));
        let charging = state.battery.is_charging.map(|is_so| one("charging", "Charging", SensorKind::Switch, f64::from(u8::from(is_so))));
        Ok(level.into_iter().chain(charging).collect())
    }

    // ---- What happens by itself

    /// Several times a second, on the thread that listens.
    pub fn look_around(&self) {
        if !self.is_open() {
            return;
        }
        let now = Instant::now();
        let limit = Limit::time_only(OWN_TIME);
        self.check_calibration(now, &limit);
        if self.is_ours()
            && self.wire.info().product_id == 0x2b0e
            && let Ok(_control) = self.control.try_lock()
            && {
                let mut state = self.state();
                std::mem::take(&mut state.check_rapid)
            }
        {
            let rapid = self.wire.call(&limit).rapid_trigger().ok().flatten();
            self.state().settings.rapid(rapid);
        }
        let may_try = now >= self.state().retry;
        // Whoever holds it sees for himself what is right now.
        if may_try
            && let Ok(mut control) = self.control.try_lock()
            && (control.is_some() || self.owes_goodbye.load(SeqCst))
            && self.settle_with(&mut control, &limit).is_err()
        {
            self.state().retry = now + Duration::from_secs(1);
        }
        let (is_stale, rests, is_due) = {
            let mut state = self.state();
            if state.flash.is_some_and(|(_, until)| now >= until) {
                state.flash = None;
                state.is_stale = true;
            }
            let every = if matches!(self.link, Link::Cable { .. }) { self.pace.ping } else { self.pace.radio };
            let is_due = now.duration_since(state.pinged) >= every;
            if is_due {
                state.pinged = now;
            }
            (state.is_stale, state.rests, is_due)
        };
        if !(self.is_ours() || rests) || !self.is_awake() || now < self.state().quiet {
            return;
        }
        if is_due {
            if !rests {
                // Without a word from the PC it may think that nobody is there.
                let _ = self.wire.call(&limit).ping();
                let _ = self.write_due(&limit);
            }
            let _ = self.see_whether_it_is_used(&limit);
        }
        if is_stale {
            let _ = self.paint(&limit);
        }
    }

    /// In software mode a wireless mouse does not fall asleep by itself. So once nobody has touched it for as long as the user has set, it goes
    /// back to its own mode, and there it sleeps. The reference sends it to sleep with a mode for that, which is better left alone.
    fn see_whether_it_is_used(&self, limit: &Limit) -> DeviceResult<()> {
        if matches!(self.link, Link::Cable { .. }) || self.radio_board().is_some() {
            return Ok(());
        }
        let minutes = match self.state().settings.choice(SLEEP) {
            Some(NEVER) => return Ok(()),
            Some(minutes) => minutes.parse().unwrap_or(USUAL_SLEEP),
            None => USUAL_SLEEP,
        };
        let Some(idle) = ask::<2>(self.wire(limit)?, 0x40, limit)? else { return Ok(()) };
        let is_idle = u32::from(u16::from_le_bytes(idle)) >= minutes.saturating_mul(60);
        let mut state = self.state();
        // A number that is always high does not count anything.
        state.rests = is_idle && (state.rests || state.was_used);
        state.was_used = !is_idle;
        Ok(())
    }
}

impl State {
    fn push(&mut self, event: KeyEvent) {
        // Nobody has come for them for a long time.
        if self.events.len() >= 64 {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
}

impl Listener for Unit {
    fn hear(&self, report: &[u8]) {
        if let &[0, 0, 3, event, low, high, ..] = report
            && let Link::Cable { events: Some(events) } = &self.link
            && report.len() == events.input_len
        {
            if let Some(calibration) = &mut self.state().calibration {
                calibration.hear(event, u16::from_le_bytes([low, high]));
            }
            return;
        }
        if let Some((target, heard)) = understand(report, self.model.speech)
            && (target == 0 || !matches!(heard, Heard::Tilted(_)))
        {
            self.heard(heard);
        }
    }

    fn tick(&self) {
        self.look_around();
    }

    fn lost(&self) {
        self.fail();
    }
}

impl Drop for Unit {
    fn drop(&mut self) {
        self.end();
    }
}

/// One setting that a device refuses is no reason to do without everything else.
pub(crate) fn accept_no(result: DeviceResult<()>) -> DeviceResult<()> {
    result.or_else(|e| if matches!(e.fault, Fault::BadReply | Fault::NotAllowed) { Ok(()) } else { Err(e) })
}

fn stop(control: Option<Control>) {
    if let Some(Control { ear: Some(ear), .. }) = control {
        ear.stop(&Limit::time_only(OWN_TIME));
    }
}

/// Behind a new receiver all of them do, whatever they do at the cable.
fn logs_in(model: &Model, link: &Link) -> bool {
    match link {
        Link::Cable { .. } => matches!(model.speech, Speech::Session { has_login: true, .. }),
        Link::Radio { receiver, .. } => receiver.dongle.speech != Speech::First,
    }
}

/// Another one each time.
pub(crate) fn nonce() -> [u8; 4] {
    let [a, b, c, d, ..] = RandomState::new().build_hasher().finish().to_le_bytes();
    [a, b, c, d]
}

/// The registers that this mouse answers for, and what is in them. The sources do not agree which one some of the mice have, so it is the mouse
/// that decides.
fn find_dpi(mouse: &Mouse, wire: &Wire, limit: &Limit) -> DeviceResult<Vec<(u8, u16)>> {
    let other: &[u8] = if mouse.dpi.registers == [0x20] { &[0x21, 0x22] } else { &[0x20] };
    for registers in [mouse.dpi.registers, other] {
        let mut found = Vec::new();
        for &register in registers {
            let value = ask::<2>(wire, register.into(), limit)?.map(u16::from_le_bytes);
            found.extend(value.filter(|value| (50..=50_000).contains(value)).map(|value| (register, value)));
        }
        if found.len() == registers.len() {
            return Ok(found);
        }
    }
    Ok(Vec::new())
}

/// The reference takes 0 for "does not know".
fn level(tenths: u16) -> Option<u16> {
    (1..=1000).contains(&tenths).then_some(tenths)
}

pub(crate) fn charging(code: u8) -> Option<bool> {
    match code {
        1 => Some(true),
        // 3 is full, on the cable.
        0 | 2 | 3 => Some(false),
        _ => None,
    }
}

fn bit(pressed: &Pressed, number: u8) -> bool {
    pressed.get(usize::from(number / 8)).is_some_and(|byte| byte >> (number % 8) & 1 == 1)
}

fn set_bit(pressed: &mut Pressed, number: usize, is_on: bool) {
    if let Some(byte) = pressed.get_mut(number / 8) {
        let mask = 1 << (number % 8);
        *byte = if is_on { *byte | mask } else { *byte & !mask };
    }
}

pub(crate) fn lock_within<'a, T>(mutex: &'a Mutex<T>, limit: &Limit) -> DeviceResult<MutexGuard<'a, T>> {
    loop {
        limit.check()?;
        match mutex.try_lock() {
            Ok(held) => return Ok(held),
            Err(TryLockError::Poisoned(held)) => return Ok(held.into_inner()),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1)),
        }
    }
}
