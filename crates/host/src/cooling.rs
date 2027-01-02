// SPDX-License-Identifier: GPL-3.0-or-later
//! The loop that controls one cooler, once a second, and whoever makes one for each of them.
mod calibration;
pub(crate) use calibration::Calibration;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, atomic::Ordering::SeqCst},
    time::Duration,
};

use nocue_core::{
    cooling::{Controlled, CoolingController, CoolingDecision, OwnRule, ProfileCatalog},
    device::{
        ChannelKind, CoolingChannel, CoolingDevice, CoolingReading, DeviceError, DeviceMode, DeviceResult, Duties, Found, Handback,
        MIN_PUMP_PERCENT,
    },
    limit::{Limit, Stop},
    option::Options,
    sensor::ids,
    state::{Alert, AlertLevel, ChannelState, CoolingStatus, DeviceKind, DeviceState, SystemState},
    store::Settings,
};

use crate::{
    Cooler, MakeController,
    emergency::{Guard, LOOK, LOOPS, URGENT},
    lock, ms, options,
    telemetry::{Hub, Readings, Sample, SharedLight},
    time::Retry,
};

/// What one pass may take.
const PASS: Duration = ms(9000);
/// What each last word through a handle may take that has failed.
const LAST: Duration = ms(550);
/// How long to look whether the cooler is all right by itself.
const GLANCE: Duration = ms(700);
/// How often to repeat a steady target on a controller that cannot confirm every duty.
const REFRESH: Duration = ms(10_000);

// A pass that takes as long as it may, with everything that follows a failure, and the second of sleep after it, must not look as if the
// loop were stuck.
const _: () = assert!(PASS.as_millis() + 2 * LAST.as_millis() + GLANCE.as_millis() + 1000 < LOOK.as_millis() * (URGENT as u128 - 2));

/// Critical ends when the coolant is this far below the limit.
const DROP: f64 = 5.;

/// A pump that runs slower than this has stopped, or is about to.
const SLOWEST_PUMP: u16 = 500;

#[derive(Default)]
struct Pump {
    /// The port could have a fan on it. Keep the pump duty floor until its owner says otherwise.
    unidentified: bool,
    /// Since when it has had time to get going. `None` before the first connection.
    since: Option<Duration>,
    /// Seen turning since then.
    turned: bool,
    bad: u8,
    good: u8,
    stopped: bool,
    /// The last time that it was not seen turning it said how fast it runs. If not, perhaps only the answer was missing.
    is_told: bool,
}

impl Pump {
    /// A pump needs a moment after the PC has started or woken up. One that was not seen turning since the last time gets no second one,
    /// or a cooler that keeps dropping out would hide that its pump stands still.
    fn connected(&mut self, at: Duration, unidentified: bool) {
        self.unidentified = unidentified;
        if self.since.is_none() || self.turned {
            self.since = Some(at);
            self.turned = false;
        }
    }

    fn turns(&self, rpm: u16) -> bool {
        if self.unidentified { rpm > 0 } else { rpm >= SLOWEST_PUMP }
    }

    fn observe(&mut self, at: Duration, rpm: Option<u16>) {
        let turns = rpm.is_some_and(|rpm| self.turns(rpm));
        self.turned |= turns;
        if self.since.is_none_or(|since| at.saturating_sub(since) < ms(10_000)) {
            return;
        }
        if turns {
            self.bad = 0;
            self.good = self.good.saturating_add(1);
            if self.good >= 5 {
                self.stopped = false;
            }
        } else {
            self.good = 0;
            self.is_told = rpm.is_some();
            self.bad = self.bad.saturating_add(1);
            if self.bad >= 5 {
                self.stopped = true;
            }
        }
    }
}

/// A cooler that ignores full speed is left to itself for a while.
#[derive(Clone, Copy, PartialEq)]
enum Rest {
    No,
    /// It has not confirmed its own mode yet. The time begins when it does.
    Due,
    Until(Duration),
}

/// What came of asking for a reading.
enum Answer {
    Good(CoolingReading),
    /// Something came, but too late to go by.
    Late,
    Nothing,
}

/// Makes a loop for every cooler that turns up.
pub(crate) struct Fleet {
    pub hub: Arc<Hub>,
    pub guard: Arc<Guard>,
    pub coolers: Vec<Arc<dyn Cooler>>,
    pub controller: MakeController,
    pub profiles: Arc<dyn ProfileCatalog>,
    pub known: BTreeSet<String>,
}

impl Fleet {
    pub fn newcomers(&mut self) -> Vec<Cooling> {
        let mut new = vec![];
        let mut failed = false;
        for source in &self.coolers {
            // Keep earlier results even when a later driver panics during discovery.
            let scan = crate::attempt(|| {
                let found = source.find().unwrap_or_else(|e| {
                    self.hub.log.problem(&format!("Looking for coolers of the kind {} {:?} - {e}", source.name(), e.fault));
                    vec![]
                });
                for found in found {
                    let number = self.known.len();
                    if self.known.contains(&found.id) {
                        if self.hub.consent.retired(&found.id) {
                            self.hub.consent.discover(&found.id, found.is_tested, &*self.hub.log);
                        }
                        continue;
                    }
                    if number == LOOPS {
                        self.hub.log.problem(&format!("noCUE controls {LOOPS} coolers at most. Another one stays in its own mode."));
                        continue;
                    }
                    self.hub.log.keep_out(&found.id);
                    self.hub.consent.discover(&found.id, found.is_tested, &*self.hub.log);
                    let id = found.id.clone();
                    let controller = (self.controller)();
                    let (hub, guard, profiles) = (self.hub.clone(), self.guard.clone(), self.profiles.clone());
                    new.push(Cooling::new(number, found, hub, guard, source.clone(), controller, profiles));
                    self.known.insert(id);
                }
            });
            failed |= scan.is_none();
        }
        self.hub.alert(
            "cooler-discovery",
            failed.then(|| Alert::new("cooler-discovery", AlertLevel::Warning, "Could not check all cooler models. noCUE will try again.")),
        );
        new
    }
}

pub(crate) struct Cooling {
    /// Its place under the watchdog.
    pub number: usize,
    id: String,
    /// What it is called, as far as anybody knows.
    name: String,
    parent: Option<String>,
    is_tested: bool,
    hub: Arc<Hub>,
    guard: Arc<Guard>,
    source: Arc<dyn Cooler>,
    controller: Box<dyn CoolingController>,
    profiles: Arc<dyn ProfileCatalog>,
    device: Option<Arc<dyn CoolingDevice>>,
    /// The guard counts it among the coolers that noCUE controls.
    is_counted: bool,
    /// What the user has set for it, as it was when somebody last saw to it.
    options: options::Tracker,
    has_coolant: bool,
    channels: Vec<CoolingChannel>,
    full: Duties,
    /// What it was last asked for, and what it said that it holds then: the same, or the next higher step that it has.
    last: Duties,
    held: Duties,
    last_write: Duration,
    /// The rules that it follows by itself now, if it is one that does that.
    rules: Option<BTreeMap<u8, OwnRule>>,
    /// `last` is full speed for safety.
    is_urgent: bool,
    /// Keep a fan that stalled during calibration at full duty until its tachometer confirms recovery.
    stalled: Option<u8>,
    /// By their channels.
    pumps: BTreeMap<u8, Pump>,
    retry: Retry,
    rest: Rest,
    /// How it was when nobody controlled it and it was asked.
    alone: Handback,
    can_hold: bool,
    critical: Option<f64>,
    /// Lowest tripped limit and last hot reading for each other cooler.
    elsewhere: BTreeMap<String, (f64, Duration)>,
    /// When everything was last told to run at full speed for safety. From there it comes down by one point a second, whatever happens in between.
    /// Neither the user nor the coolant should get a shock.
    full_at: Option<Duration>,
    misses: u8,
    silent: u8,
    mismatches: u8,
    /// Passes in a row in which full speed was needed and did not arrive.
    ignored: u8,
    /// Attempts in a row to take control that did not get as far as full speed. Each one puts the cooler in software mode for a moment,
    /// with whatever speeds it had there before.
    refused: u8,
    /// How often it was left to itself because of that. Each time it gets twice as long: perhaps noCUE does not know a part of it.
    rests: u8,
    /// Why it is not under control, for the user.
    trouble: Option<String>,
}

impl Cooling {
    pub fn new(
        number: usize,
        found: Found,
        hub: Arc<Hub>,
        guard: Arc<Guard>,
        source: Arc<dyn Cooler>,
        controller: Box<dyn CoolingController>,
        profiles: Arc<dyn ProfileCatalog>,
    ) -> Self {
        Self {
            number,
            id: found.id,
            name: found.name,
            parent: found.parent,
            is_tested: found.is_tested,
            hub,
            guard,
            source,
            controller,
            profiles,
            device: None,
            is_counted: false,
            options: options::Tracker::new(Options::new()),
            has_coolant: false,
            channels: vec![],
            full: Duties::new(),
            last: Duties::new(),
            held: Duties::new(),
            last_write: Duration::ZERO,
            rules: None,
            is_urgent: false,
            stalled: None,
            pumps: BTreeMap::new(),
            retry: Retry::default(),
            rest: Rest::No,
            alone: Handback::Failed,
            can_hold: false,
            critical: None,
            elsewhere: BTreeMap::new(),
            full_at: None,
            misses: 0,
            silent: 0,
            mismatches: 0,
            ignored: 0,
            refused: 0,
            rests: 0,
            trouble: None,
        }
    }

    /// Whoever ends the run sees to the rest.
    fn is_over(&self, stop: &Stop) -> bool {
        stop.is_requested() || self.guard.is_ending()
    }

    pub fn tick(&mut self, stop: &Stop) {
        if self.is_over(stop) {
            return;
        }
        let Err(e) = self.step(stop, &Limit::new(PASS, stop)) else { return };
        if self.is_over(stop) {
            return;
        }
        self.hub.log.problem(&format!("{} {:?} - {e}", self.name, e.fault));
        self.trouble = Some(e.message);
        if self.refused >= 5 {
            self.rests = (self.rests + 1).min(6);
            self.give_up();
        }
        // A write may have succeeded but lost its reply. Full speed is the best that can be left behind, should the cooler not get back to
        // its own mode.
        if let Some(dev) = &self.device
            && !self.full.is_empty()
        {
            let _ = dev.set_duties(&self.full, &Limit::new(LAST, stop));
        }
        self.release_for_run(stop);
        self.leave_alone(stop);
        if self.is_over(stop) {
            return;
        }
        self.close();
        self.retry.failed(self.hub.clock.now());
        self.offline();
    }

    /// A stalled call may return while the watchdog is still attempting a rescue. After that nothing may be sent any more.
    fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.guard.is_ending() {
            return Err(DeviceError::stopped());
        }
        limit.check()
    }

    /// Whether noCUE may control it. If its owner has not said anything, only if somebody has seen that work.
    fn consent(&self) -> Option<bool> {
        let settings = lock(&self.hub.settings);
        settings.config.devices.get(&self.id).and_then(|device| device.control).or(self.is_tested.then_some(true))
    }

    /// The owner has not granted control. If necessary, finish a previous handback.
    fn stay_away(&mut self, stop: &Stop) {
        let pending = self.hub.consent.pending(&self.id);
        if self.device.is_some() {
            self.hub.log.event(&format!("{} is no longer controlled by noCUE.", self.name));
            self.release_for_run(stop);
            // If the last command failed before relinquishing the seat, a check while still seated
            // would spare our own handle and could retire the recovery record too early.
            self.close();
            self.leave_alone(stop);
        } else if pending {
            // A crash or failed handback may have left this cooler in software mode.
            self.leave_alone(stop);
        }
        if pending && !self.is_over(stop) && matches!(self.alone, Handback::Done { .. }) {
            self.hub.consent.returned(&self.id);
        }
        // The last reading is no longer a live alarm. Keep the safety latches for a future reconnect
        // and leave the separate handback alarm until the device confirms it is safe.
        for key in ["pump", "coolant", "cooling", "conflict", "ignored"] {
            self.alert(key, None);
        }
        self.rest = Rest::No;
        self.rests = 0;
        self.refused = 0;
        self.ignored = 0;
        self.mismatches = 0;
        self.retry.reset();
    }

    fn unmanaged(&self, needs_consent: bool, problem: Option<String>) {
        let device = DeviceState {
            connected: true,
            is_tested: self.is_tested,
            parent: self.parent.clone(),
            problem,
            needs_consent,
            ..self.hub.missing(DeviceKind::Cooler, &self.id, &self.name)
        };
        self.hub.publish(&self.id, SystemState { devices: vec![device], ..Default::default() }, Readings::default());
    }

    fn step(&mut self, stop: &Stop, pass: &Limit) -> DeviceResult<()> {
        if self.hub.consent.retired(&self.id) {
            self.stay_away(stop);
            self.alert("release", None);
            self.hub.publish(&self.id, SystemState::default(), Readings::default());
            return Ok(());
        }
        let consent = self.consent();
        if consent != Some(true) {
            self.stay_away(stop);
            self.unmanaged(consent.is_none(), None);
            return Ok(());
        }
        self.follow_options(stop, pass);
        let dev = if let Some(dev) = self.device.clone() {
            if lock(&self.hub.lights).get(&self.id).is_some_and(|g| g.lost.load(SeqCst)) {
                return Err(DeviceError::lost("Cooler disconnected."));
            }
            match dev.mode(&pass.at_most(ms(1000))) {
                Ok(DeviceMode::Software) => {}
                Ok(DeviceMode::Onboard) => self.enter(&dev, pass)?,
                Err(e) if !e.is_lost() => {
                    self.hub.log.problem(&format!("Mode of {} {:?} - {e}", self.name, e.fault));
                    return self.apply(&dev, self.hub.clock.now(), &Answer::Nothing, pass);
                }
                Err(e) => return Err(e),
            }
            dev
        } else {
            if !self.hub.consent.recoverable(&self.id, self.is_tested) {
                self.unmanaged(
                    false,
                    Some("Windows could not save the cooling recovery record. noCUE will retry before taking control.".into()),
                );
                return Ok(());
            }
            let Some(dev) = self.connect(stop, pass)? else {
                self.offline();
                return Ok(());
            };
            dev
        };

        let taken = self.hub.clock.now();
        let limit = pass.at_most(ms(2000));
        self.check(&limit)?;
        let answer = match dev.read(&limit) {
            Ok(part) if part.broken.is_some() => {
                self.heed(taken, &part);
                self.raise_alarms();
                return Err(part.broken.unwrap_or_else(|| DeviceError::lost("Cooler disconnected.")));
            }
            Ok(r) if !limit.remaining().is_zero() && self.hub.clock.now().saturating_sub(taken) < ms(2000) => Answer::Good(r),
            Ok(late) => {
                self.hub.log.problem(&format!("Readings of {} came too late.", self.name));
                self.heed(taken, &late);
                Answer::Late
            }
            Err(e) if !e.is_lost() => {
                self.hub.log.problem(&format!("Readings of {} {:?} - {e}", self.name, e.fault));
                Answer::Nothing
            }
            Err(e) => return Err(e),
        };
        self.apply(&dev, taken, &answer, pass)
    }

    /// `None` when there is none, or when it is not time to try again.
    fn connect(&mut self, stop: &Stop, pass: &Limit) -> DeviceResult<Option<Arc<dyn CoolingDevice>>> {
        let now = self.hub.clock.now();
        let may = match self.rest {
            // Taking control is as good as handing back, so as long as one does not confirm that, there is no time to lose.
            Rest::No => self.alone == Handback::Failed || self.retry.ready(now),
            Rest::Due => false,
            Rest::Until(end) => now >= end,
        };
        if may && self.rest != Rest::No {
            // Another chance.
            self.rest = Rest::No;
            self.ignored = 0;
            self.refused = 0;
        }
        if !may {
            // Where there is no cooler, looking for one now and then is enough.
            if self.alone != Handback::NoCooler || self.rest == Rest::Due {
                self.leave_alone(stop);
            }
            return Ok(None);
        }
        // Opening a cooler includes software mode.
        if !std::mem::replace(&mut self.is_counted, true) {
            self.guard.takes();
        }
        self.refused = self.refused.saturating_add(1);
        let options = lock(&self.hub.settings).config.devices.get(&self.id).map(|d| d.options.clone()).unwrap_or_default();
        let Some(dev) = self.source.open(&self.id, &options, &pass.at_most(ms(5000)))? else {
            self.let_go();
            self.leave_alone(stop);
            self.hub.log.problem(&format!("{} unavailable. Retrying.", self.name));
            self.retry.failed(now);
            self.refused = 0;
            return Ok(None);
        };
        self.options = options::Tracker::new(options);
        self.device = Some(dev.clone());
        self.name.clone_from(&dev.identity().name);
        self.has_coolant = dev.has_coolant();
        let now = self.hub.clock.now();
        for channel in dev.channels().iter().filter(|c| c.kind == ChannelKind::Pump || dev.is_unidentified_port(c.index)) {
            self.pumps.entry(channel.index).or_default().connected(now, dev.is_unidentified_port(channel.index));
        }
        self.misses = 0;
        self.silent = 0;
        self.enter(&dev, pass)?;
        self.refused = 0;
        self.rests = 0;
        self.trouble = None;
        self.hub.log.event(&format!("{} connected.", self.name));
        Ok(Some(dev))
    }

    /// What the user has changed since. Some of it needs a new start: which fans there are, for example.
    fn follow_options(&mut self, stop: &Stop, pass: &Limit) {
        let Some(dev) = self.device.clone() else { return };
        let wanted = lock(&self.hub.settings).config.devices.get(&self.id).map(|d| d.options.clone()).unwrap_or_default();
        let Some(change) = self.options.follow(&*dev, wanted, self.hub.clock.now(), &pass.at_most(ms(1000))) else { return };
        self.options.report(&self.hub, &self.id, "cooler-setting");
        for problem in change.problems {
            self.hub.log.problem(&format!("{} - {problem}", self.name));
        }
        if change.reopens {
            self.hub.log.event(&format!("{} starts again with other settings.", self.name));
            self.release_for_run(stop);
            self.leave_alone(stop);
            self.close();
            self.retry.reset();
        }
    }

    /// The last command has been sent.
    fn let_go(&mut self) {
        if std::mem::take(&mut self.is_counted) {
            self.guard.lets_go();
        }
    }

    /// Its own mode is better than what noCUE achieves. Leaves it alone for a minute or longer, counted from the moment it confirms that.
    fn give_up(&mut self) {
        self.alert(
            "ignored",
            Some(Alert::new(
                "cooler-ignored",
                AlertLevel::Critical,
                "The cooler does not follow noCUE, so it runs in its own mode for now. Close other fan control software, or restart the PC.",
            )),
        );
        self.rest = Rest::Due;
    }

    /// Nobody here controls it at the moment, so it has to confirm that it looks after itself. Asked in every pass, because another program
    /// could have come and gone in between. Whoever ends the run sees to the rest.
    fn leave_alone(&mut self, stop: &Stop) {
        let result = self.source.hand_back_one(&self.id, &Limit::new(GLANCE, stop));
        if self.is_over(stop) {
            return;
        }
        self.hub.looked_after_one(&self.id, result);
        let is_done = matches!(result, Handback::Done { .. });
        if is_done && self.alone == Handback::Failed {
            // It is back.
            self.retry.reset();
        }
        if is_done && self.rest == Rest::Due {
            let time = ms(60_000) * (1 << self.rests.saturating_sub(1));
            self.rest = Rest::Until(self.hub.clock.now().saturating_add(time));
        }
        self.alone = result;
    }

    /// What came too late or broke off is not good enough to go by. It can still tell that something is wrong, but never that all is well.
    fn heed(&mut self, at: Duration, part: &CoolingReading) {
        let limit = lock(&self.hub.settings).config.cooling.critical_coolant;
        if self.has_coolant && part.coolant.is_some_and(|t| t >= limit) {
            self.trip(limit);
        }
        for (&index, pump) in &mut self.pumps {
            let rpm = part.channels.iter().find(|c| c.index == index).and_then(|c| c.rpm);
            // No speed is a bad sign as well, unless the connection was gone before anybody asked for it.
            if rpm.map_or(part.broken.is_none(), |rpm| !pump.turns(rpm)) {
                pump.observe(at, rpm);
            }
        }
    }

    fn is_pump_stopped(&self) -> bool {
        self.pumps.values().any(|pump| pump.stopped)
    }

    fn trip(&mut self, limit: f64) {
        let threshold = self.critical.unwrap_or(limit).min(limit);
        self.critical = Some(threshold);
        self.hub.hot(&self.id, threshold);
    }

    /// The fans here may be all that cools the liquid of another cooler. Nobody knows what is mounted where.
    fn watch_others(&mut self, sample: &Sample, limit: f64) {
        let at = sample.sensors.at;
        // A reading from a different cooler cannot establish that a missing one has cooled down.
        self.elsewhere.retain(|id, (trip, seen)| match sample.other_coolants.get(id) {
            Some(&t) => {
                *seen = at;
                t > *trip - DROP
            }
            None => at.saturating_sub(*seen) < ms(60_000),
        });
        for (id, &limit) in &sample.hot_limits {
            let (trip, seen) = self.elsewhere.entry(id.clone()).or_insert((limit, at));
            *trip = trip.min(limit);
            *seen = at;
        }
        for (id, &t) in &sample.other_coolants {
            if t >= limit {
                let (trip, _) = self.elsewhere.entry(id.clone()).or_insert((limit, at));
                *trip = trip.min(limit);
            }
        }
    }

    /// The duties of the profile, unless the way down from full speed is still higher.
    fn land(&mut self, mut duties: Duties, at: Duration) -> Duties {
        let Some(since) = self.full_at else { return duties };
        let level = 100u64.saturating_sub(at.saturating_sub(since).as_secs()) as u8;
        if level == 0 {
            self.full_at = None;
        }
        for duty in duties.values_mut() {
            *duty = level.max(*duty);
        }
        duties
    }

    /// What it makes of its rules now, as far as anybody can tell.
    fn speeds(&self, rules: &BTreeMap<u8, OwnRule>, coolant: Option<f64>) -> Duties {
        let speed = |rule: &OwnRule| match rule {
            OwnRule::Fixed(duty) => Some(*duty),
            OwnRule::Curve(points) => coolant.map(|coolant| self.profiles.evaluate(points, coolant)),
        };
        rules.iter().filter_map(|(index, rule)| Some((*index, speed(rule)?))).collect()
    }

    /// What it is expected to say from now on. Nothing if it drives itself: it gets there in its own time, and what noCUE has set there is all it has,
    /// so nobody could leave it to something better.
    fn set(&self, dev: &Arc<dyn CoolingDevice>, duties: &Duties, limit: &Limit) -> DeviceResult<Duties> {
        if self.channels.is_empty() {
            return Ok(Duties::new());
        }
        let held = dev.set_duties(duties, limit)?;
        Ok(if dev.self_driving().is_some() { Duties::new() } else { held })
    }

    fn enter(&mut self, dev: &Arc<dyn CoolingDevice>, pass: &Limit) -> DeviceResult<()> {
        self.forget_calibration();
        lock(&self.hub.lights).remove(&self.id);
        self.last.clear();
        self.rules = None;
        self.can_hold = false;
        self.full.clear();
        self.guard.debt.raise();
        self.channels = dev.channels().to_vec();
        self.full = self.channels.iter().map(|c| (c.index, 100)).collect();
        let pumps = self.channels.iter().filter(|c| c.kind == ChannelKind::Pump).count();
        if self.has_coolant && pumps == 0 || self.channels.len() != self.full.len() {
            // Never send even a fallback write with an incomplete map.
            self.full.clear();
            return Err(DeviceError::bad_reply("Invalid cooler channels."));
        }
        // A pump port may have been reclassified as a fan when reopening with new options.
        self.pumps.retain(|index, _| {
            self.channels.iter().any(|c| c.index == *index && (c.kind == ChannelKind::Pump || dev.is_unidentified_port(c.index)))
        });
        let limit = pass.at_most(ms(2000));
        self.check(&limit)?;
        dev.set_mode(DeviceMode::Software, &limit)?;
        // Software mode restores old duties. No discovery, log or read may intervene.
        let write = pass.at_most(ms(2000));
        self.check(&write)?;
        self.held = self.set(dev, &self.full, &write)?;
        self.last_write = self.hub.clock.now();
        // Whether full speed arrives was a question before this, and it still is. A cooler that keeps falling back to its own mode must not
        // hide that.
        self.last.clone_from(&self.full);
        self.controller.reset();
        Ok(())
    }

    fn decide(&mut self, settings: &Settings, sample: &Sample, missing: bool, self_driving: bool) -> CoolingDecision {
        // A hub may only have lights and probes. Keep reading it so a newly connected fan is noticed.
        if self.channels.is_empty() {
            return CoolingDecision {
                duties: Duties::new(),
                follows: BTreeMap::new(),
                status: CoolingStatus::Normal,
                reason: String::new(),
            };
        }
        let config = &settings.config.cooling;
        let temp = sample.sensors.get(ids::COOLANT);
        self.misses = if missing { self.misses.saturating_add(1) } else { 0 };
        // Even when overridden, the controller needs the hot samples in its history.
        let controlled = Controlled { device_id: &self.id, channels: &self.channels, has_coolant: self.has_coolant, self_driving };
        let mut result = self.controller.decide(config, controlled, &sample.sensors);
        let limit = config.critical_coolant;
        if self.has_coolant && temp.is_some_and(|t| t >= limit) {
            self.trip(limit);
        }
        self.watch_others(sample, limit);
        let full = |status, reason| CoolingDecision { duties: self.full.clone(), follows: BTreeMap::new(), status, reason };
        if self.has_coolant
            && let Some(trip) = self.critical
        {
            if missing || !temp.is_some_and(|t| t <= trip - DROP) {
                return full(CoolingStatus::Critical, String::new());
            }
            self.critical = None;
        }
        if !self.elsewhere.is_empty() {
            return full(CoolingStatus::Critical, String::new());
        }
        if settings.loading() {
            return full(
                CoolingStatus::Failsafe,
                "noCUE is still reading its settings. Fans and pump run at full speed until they load.".into(),
            );
        }
        if matches!(result.status, CoolingStatus::Critical | CoolingStatus::Failsafe) {
            return full(result.status, result.reason);
        }
        if !settings.usable || !limit.is_finite() {
            return full(CoolingStatus::Failsafe, "Cooling settings are unavailable. Check and save your profile.".into());
        }
        if missing && self.misses < 3 && self.can_hold {
            // Whatever else is wrong does not go away for that long.
            return CoolingDecision {
                duties: self.last.clone(),
                follows: result.follows,
                status: CoolingStatus::Normal,
                reason: result.reason,
            };
        }
        if missing {
            return full(CoolingStatus::Failsafe, "No coolant reading. Check the cooler's USB connection.".into());
        }
        if result.status != CoolingStatus::Normal
            || result.duties.len() != self.channels.len()
            || self.channels.iter().any(|ch| {
                !result.duties.get(&ch.index).is_some_and(|p| *p <= 100 && (ch.kind != ChannelKind::Pump || *p >= MIN_PUMP_PERCENT))
            })
        {
            return full(CoolingStatus::Failsafe, "Invalid fan speeds. Check the active profile.".into());
        }
        if sample.missing_coolant && temp.is_some() && result.reason.is_empty() {
            result.reason = "A coolant sensor has stopped reporting. Following the hottest remaining reading. Check the connection.".into();
        }
        result
    }

    fn alert(&self, key: &'static str, alert: Option<Alert>) {
        self.hub.alert_of(&self.id, key, alert);
    }

    /// About every pump that does not turn, or that says nothing. Full speed is right for both, but only one of them has the PC overheat soon.
    fn pump_alarm(&self) -> Option<Alert> {
        let named = |is_told: bool| {
            let bad = self.channels.iter().filter(|c| self.pumps.get(&c.index).is_some_and(|p| p.stopped && p.is_told == is_told));
            bad.map(|channel| channel.name.as_str()).collect::<Vec<_>>()
        };
        let (stopped, silent) = (named(true), named(false));
        // There is no need to say which one if there is only one.
        let name = |names: &[&str]| if self.pumps.len() > 1 { names.join(" and ") } else { "The pump".into() };
        if !stopped.is_empty() {
            let text = format!("{} may have stopped. Shut down the PC and check the pump.", name(&stopped));
            Some(Alert::new("pump-stopped", AlertLevel::Critical, text))
        } else if !silent.is_empty() {
            let text = format!("{} does not say how fast it runs, so everything runs at full speed. Check that it runs.", name(&silent));
            Some(Alert::new("pump-silent", AlertLevel::Critical, text))
        } else {
            None
        }
    }

    /// The two alarms that only the user can do something about.
    fn raise_alarms(&self) {
        if self.is_pump_stopped() {
            self.alert("pump", self.pump_alarm());
        }
        if self.critical.is_some() {
            self.alert("coolant", self.coolant_alarm());
        }
    }

    /// Whoever has the coolant raises the alarm. The others only say why they are so loud.
    fn coolant_alarm(&self) -> Option<Alert> {
        if self.critical.is_some() && self.has_coolant {
            Some(Alert::new("coolant-critical", AlertLevel::Critical, "Coolant is too hot. Check the pump and fans."))
        } else {
            let text = "The coolant of another cooler is too hot, so everything here runs at full speed as well.";
            (!self.elsewhere.is_empty() || self.critical.is_some()).then(|| Alert::new("coolant-elsewhere", AlertLevel::Warning, text))
        }
    }

    /// Says what is wrong before anything is written. The write may fail, and then nobody else would say it. It stays until a later pass
    /// shows that it is over.
    fn announce(&self, decision: &CoolingDecision) {
        self.alert("pump", self.pump_alarm());
        self.alert("coolant", if decision.status == CoolingStatus::Critical { self.coolant_alarm() } else { None });
        let reason = decision.reason.trim();
        self.alert(
            "cooling",
            match decision.status {
                CoolingStatus::Critical => None,
                CoolingStatus::Failsafe => {
                    let reason =
                        if reason.is_empty() { "Fans and pump have to run at full speed. Check the sensors and settings." } else { reason };
                    Some(Alert::new("cooling-failsafe", AlertLevel::Critical, reason))
                }
                _ => (!reason.is_empty()).then(|| Alert::new("sensor-fallback", AlertLevel::Warning, reason)),
            },
        );
        self.alert(
            "conflict",
            (self.mismatches >= 3).then(|| {
                Alert::new("duty-conflict", AlertLevel::Warning, "Fan or pump speeds keep changing. Close other fan control software.")
            }),
        );
    }

    fn apply(&mut self, dev: &Arc<dyn CoolingDevice>, at: Duration, answer: &Answer, pass: &Limit) -> DeviceResult<()> {
        self.check(pass)?;
        let reading = if let Answer::Good(reading) = answer { Some(reading) } else { None };
        let readings = Readings::of_cooler(at, self.has_coolant, reading, &self.channels);
        let sample = self.hub.sample(&self.id, self.has_coolant, &readings);
        // A total silence says nothing about the pumps. A reply without a valid tachometer does.
        if let Some(reading) = reading {
            for (&index, pump) in &mut self.pumps {
                let rpm = reading.channels.iter().find(|c| c.index == index).and_then(|c| c.rpm);
                pump.observe(at, rpm);
            }
        }
        let settings = lock(&self.hub.settings).clone();
        // Without coolant of its own there is nothing that could be missing. The controller finds something else to go by.
        let missing = self.has_coolant && !sample.sensors.get(ids::COOLANT).is_some_and(|v| v > 0.);
        let self_driving = dev.self_driving();
        let mut decision = self.decide(&settings, &sample, missing, self_driving.is_some());
        // One that follows rules by itself is not told a speed that would be wrong once noCUE is gone.
        let own = self_driving.filter(|_| !self.channels.is_empty() && decision.status == CoolingStatus::Normal).map(|own| {
            let controlled =
                Controlled { device_id: &self.id, channels: &self.channels, has_coolant: self.has_coolant, self_driving: true };
            (own, self.controller.rules(&settings.config.cooling, controlled, &sample.sensors, &own.abilities()))
        });
        if let Some((_, own)) = &own {
            decision.reason.clone_from(&own.reason);
            let curves = own.rules.iter().filter(|(_, rule)| matches!(rule, OwnRule::Curve(_)));
            decision.follows = curves.map(|(index, _)| (*index, ids::COOLANT.into())).collect();
        }

        let actual = |i| reading.and_then(|r| r.channels.iter().find(|c| c.index == i));
        let mut mismatch = false;
        let mut unknown = false;
        for (i, expected) in &self.held {
            match actual(*i).and_then(|c| c.duty) {
                None if self.channels.iter().any(|c| c.index == *i && !c.tells_duty) => {}
                None => unknown = true,
                Some(d) if d != *expected => mismatch = true,
                _ => {}
            }
        }
        match (mismatch, unknown) {
            (true, _) => {
                self.mismatches = self.mismatches.saturating_add(1);
                // Only what was needed for safety counts here. Below that somebody else may well want something else.
                self.ignored = if self.is_urgent { self.ignored.saturating_add(1) } else { 0 };
            }
            // A channel that says nothing for once neither confirms nor clears it.
            (false, true) => {}
            (false, false) => {
                self.mismatches = 0;
                self.ignored = 0;
            }
        }
        if self.mismatches == 3 {
            // Somebody else is there. Perhaps iCUE, and nobody noticed.
            self.hub.is_suspicious.store(true, SeqCst);
        }
        self.announce(&decision);
        let is_pump_stopped = self.is_pump_stopped();
        let is_safety = is_pump_stopped || decision.status != CoolingStatus::Normal;
        if is_safety && self.ignored >= 5 {
            // Full speed is needed and does not arrive. The cooler's own mode is better than that.
            self.give_up();
            return Err(DeviceError::bad_reply("The cooler does not follow."));
        }
        if reading.is_some() && !mismatch && !unknown {
            self.alert("ignored", None);
        }

        // Settings that are only being loaded are no emergency.
        if is_pump_stopped || is_safety && !settings.loading() {
            // Before the write, because it may arrive although nobody hears about it.
            self.full_at = Some(at);
        }
        let healthy = !is_safety
            && !missing
            && !mismatch
            && !unknown
            && decision.reason.is_empty()
            && self.full_at.is_none()
            && decision.follows.values().all(|id| sample.sensors.get(id).is_some());
        // Never delay an emergency write to resolve the profile.
        let profile = healthy.then(|| self.profiles.resolve(&settings.config.cooling));
        let floor = self.calibration_floor(dev.as_ref(), reading, &sample, profile.as_ref(), settings.config.cooling.critical_coolant);
        let write = pass.at_most(ms(2000));
        let target = if let Some((own, wanted)) = own.filter(|_| !is_safety) {
            // A reading that is missing for once changes nothing. It follows its own.
            if self.rules.as_ref() != Some(&wanted.rules) {
                self.check(&write)?;
                own.set_rules(&wanted.rules, &write)?;
                self.last.clear();
                self.held.clear();
            }
            let coolant = sample.sensors.get(ids::COOLANT);
            let target = self.speeds(&wanted.rules, coolant);
            self.rules = Some(wanted.rules);
            target
        } else {
            let mut target = if is_safety { self.full.clone() } else { self.land(decision.duties, at) };
            if let Some((index, floor)) = floor
                && let Some(duty) = target.get_mut(&index)
            {
                *duty = (*duty).max(floor);
            }
            // A write may be acknowledged but lost or overwritten. Without readback the next safety pass must try again.
            let refresh = self.channels.iter().any(|c| !c.tells_duty)
                && (is_safety || self.hub.clock.now().saturating_sub(self.last_write) >= REFRESH);
            if mismatch || unknown || missing || refresh || target != self.last {
                self.check(&write)?;
                self.rules = None;
                self.held = self.set(dev, &target, &write)?;
                self.last_write = self.hub.clock.now();
                self.last.clone_from(&target);
            }
            target
        };
        self.is_urgent = is_safety;
        if !missing {
            self.retry.reset();
            self.alert("release", None);
        }
        self.can_hold = !is_safety && (!missing || self.can_hold);

        let channels = self
            .channels
            .iter()
            .map(|ch| {
                let a = actual(ch.index);
                ChannelState {
                    device_id: self.id.clone(),
                    index: ch.index,
                    key: ch.key.clone(),
                    kind: ch.kind,
                    name: ch.name.clone(),
                    rpm: a.and_then(|c| c.rpm),
                    duty: a.and_then(|c| c.duty),
                    target: target.get(&ch.index).copied(),
                    follows: if is_safety { None } else { decision.follows.get(&ch.index).cloned() },
                }
            })
            .collect();
        let cooling = if is_pump_stopped { CoolingStatus::Critical } else { decision.status };
        let device = DeviceState {
            parent: self.parent.clone(),
            cooling: Some(cooling),
            options: dev.options(),
            ..self.hub.connected(DeviceKind::Cooler, dev.identity(), &[])
        };
        let active_profile_id = profile.unwrap_or_else(|| self.profiles.resolve(&settings.config.cooling)).id;
        self.hub.publish(
            &self.id,
            SystemState { cooling, channels, active_profile_id, devices: vec![device], ..Default::default() },
            readings,
        );
        self.silent = if matches!(answer, Answer::Nothing) { self.silent.saturating_add(1) } else { 0 };
        if self.silent >= 15 {
            return Err(DeviceError::bad_reply("Cooler stopped answering. Reconnecting."));
        }
        if !lock(&self.hub.lights).contains_key(&self.id)
            && let Some(device) = dev.clone().lights()
        {
            lock(&self.hub.lights).insert(self.id.clone(), Arc::new(SharedLight { device, lost: false.into() }));
        }
        Ok(())
    }

    fn offline(&self) {
        let missing = self.hub.missing(DeviceKind::Cooler, &self.id, &self.name);
        let device = DeviceState {
            cooling: Some(CoolingStatus::Disconnected),
            parent: self.parent.clone(),
            is_tested: self.is_tested,
            problem: self.trouble.clone().or(missing.problem),
            ..missing
        };
        let readings = Readings::of_cooler(self.hub.clock.now(), self.has_coolant, None, &[]);
        self.hub.publish(&self.id, SystemState { devices: vec![device], ..Default::default() }, readings);
    }

    /// The watchdog has just verified that we are alone, independently of the run.
    pub fn release(&self) {
        self.release_with(&Limit::time_only(LAST));
    }

    pub fn release_for_run(&self, stop: &Stop) {
        self.release_with(&Limit::new(LAST, stop).cleanup(LAST));
    }

    /// Hands the cooler back through the handle that is open anyway. That is quick, and works even if Windows has nothing left for another
    /// one. Nobody relies on it: every cooler is asked again after that.
    fn release_with(&self, limit: &Limit) {
        lock(&self.hub.calibration).forget(&self.id);
        lock(&self.hub.lights).remove(&self.id);
        if !limit.is_stopped()
            && let Some(dev) = &self.device
            && let Err(e) = dev.set_mode(DeviceMode::Onboard, limit)
        {
            self.hub.log.problem(&format!("{} did not confirm onboard mode {:?} - {e}", self.name, e.fault));
        }
    }

    fn close(&mut self) {
        self.alert("cooler-setting", None);
        self.forget_calibration();
        lock(&self.hub.lights).remove(&self.id);
        self.full.clear();
        self.hub.publish(&self.id, SystemState::default(), Readings::default());
        if let Some(dev) = self.device.take() {
            dev.close();
        }
        self.let_go();
    }

    /// The end of a run. What it has found out about the pump, the coolant and a cooler that does not follow is still true in the next one.
    pub fn parked(&mut self) {
        self.retry.reset();
        for old in ["coolant", "cooling", "conflict"] {
            self.alert(old, None);
        }
        if self.rest == Rest::No {
            self.alert("ignored", None);
        }
        self.close();
    }
}
