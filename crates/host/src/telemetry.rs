// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

use nocue_core::{
    config::NoCueConfig,
    device::{ChannelKind, CoolingChannel, CoolingReading, DeviceIdentity, Handback, LedZone, LightingDevice, Measured},
    option::OptionValue,
    scene::{Moment, Signals, scene_option},
    sensor::{SensorInfo, SensorKind, SensorSnapshot, ids},
    state::{Alert, AlertLevel, CoolingStatus, DeviceKind, DeviceState, Stranger, SystemState},
    store::{Log, Settings, SettingsStore},
};

use crate::{
    consent::{Answers, Consent},
    cooling::Calibration,
    keys::Desk,
    lock, ms,
    options::Changed,
    platform,
    scenes::{self, Stage},
    time::Clock,
};

/// How old a reading may be before nobody goes by it any more.
pub(crate) const FRESH: Duration = ms(3000);

#[derive(Default)]
pub(crate) struct Sample {
    pub sensors: SensorSnapshot,
    pub info: Vec<SensorInfo>,
    /// A cooler can only clear its own overtemperature alarm.
    pub other_coolants: BTreeMap<String, f64>,
    /// Thresholds crossed on incomplete or late replies. Never temperatures to follow.
    pub hot_limits: BTreeMap<String, f64>,
    /// A member of the shared coolant source has stopped reporting.
    pub missing_coolant: bool,
}

impl Sample {
    pub fn hottest_elsewhere(&self) -> Option<f64> {
        self.other_coolants.values().copied().reduce(f64::max)
    }

    fn add(&mut self, id: String, name: &str, kind: SensorKind, value: Option<f64>) {
        if let Some(value) = value.filter(|v| v.is_finite()) {
            self.sensors.values.insert(id.clone(), value);
        }
        self.info.push(SensorInfo { id, name: name.into(), kind });
    }
}

/// What one device has measured. Each value goes by its own part of a sensor id, for example "coolant".
#[derive(Clone, Default)]
pub(crate) struct Readings {
    pub at: Duration,
    pub list: Vec<(String, String, SensorKind, Option<f64>)>,
}

impl Readings {
    pub fn of_cooler(at: Duration, has_coolant: bool, reading: Option<&CoolingReading>, channels: &[CoolingChannel]) -> Self {
        let mut list = vec![];
        let mut add = |part: String, name: &str, kind, value: Option<f64>| list.push((part, name.to_owned(), kind, value));
        let part = |id: &str| id.trim_start_matches("cooler.").to_owned();
        if has_coolant {
            add(part(ids::COOLANT), "Coolant", SensorKind::Temperature, reading.and_then(|r| r.coolant));
        }
        // Whoever has no probe does not need to see that it is missing.
        if has_coolant || reading.is_some_and(|r| r.probe.is_some()) {
            add(part(ids::COOLER_PROBE), "External probe", SensorKind::Temperature, reading.and_then(|r| r.probe));
        }
        let mut pumps = 0;
        for ch in channels {
            let id = match ch.kind {
                // The first one is what everybody means. Any other one goes by its channel.
                ChannelKind::Pump if pumps == 0 => part(ids::PUMP_RPM),
                ChannelKind::Pump => format!("pump{}.rpm", ch.index),
                ChannelKind::Fan => part(&ids::fan_rpm(ch.index)),
            };
            pumps += usize::from(ch.kind == ChannelKind::Pump);
            let rpm = reading.and_then(|r| r.channels.iter().find(|c| c.index == ch.index)).and_then(|c| c.rpm);
            add(id, &ch.name, SensorKind::Speed, rpm.map(f64::from));
        }
        for Measured { id, name, kind, value } in reading.iter().flat_map(|r| &r.others) {
            add(id.clone(), name, *kind, Some(*value));
        }
        Self { at, list }
    }

    fn has(&self, id: &str) -> bool {
        self.list.iter().any(|(part, ..)| Some(part.as_str()) == id.strip_prefix("cooler."))
    }

    /// `None` without a reading, or with one that cannot be true.
    fn coolant(&self) -> Option<f64> {
        let (.., value) = self.list.iter().find(|(part, ..)| Some(part.as_str()) == ids::COOLANT.strip_prefix("cooler."))?;
        value.filter(|t| t.is_finite() && *t > 0.)
    }
}

// A generation changes on every entry to software mode, including on the same handle.
pub(crate) struct SharedLight {
    pub device: Arc<dyn LightingDevice>,
    pub lost: AtomicBool,
}

struct Report {
    id: String,
    state: SystemState,
    readings: Readings,
}

/// IPC uses Arc identity to decide when to send a configuration. A damaged file must not
/// cause a new backup to be sent to every client on every tick.
struct Recovered {
    source: Arc<NoCueConfig>,
    answers: Answers,
    shown: Arc<NoCueConfig>,
}

pub(crate) struct Hub {
    pub clock: Clock,
    /// Cloned for the lifetime of each peripheral worker.
    pub devices_running: Arc<()>,
    pub log: Arc<dyn Log>,
    /// With the scenes that are on, so this is what applies now. Only the store has what the user has saved.
    pub settings: Mutex<Settings>,
    /// The ids of those scenes, the one on top last.
    pub scenes: Mutex<Vec<String>>,
    pub stage: Stage,
    pub moment: Box<dyn Fn() -> Moment + Send + Sync>,
    pub consent: Consent,
    /// Which session the user sees.
    pub session: fn() -> u32,
    pub external: Mutex<Arc<Sample>>,
    /// The lights of every cooler that noCUE controls now, by its id.
    pub lights: Mutex<BTreeMap<String, Arc<SharedLight>>>,
    /// Everything else that is there, by its id.
    pub lamps: Mutex<BTreeMap<String, DeviceState>>,
    pub screens: Mutex<BTreeMap<String, DeviceState>>,
    pub meters: Mutex<BTreeMap<String, (DeviceState, Readings)>>,
    pub keys: Mutex<BTreeMap<String, DeviceState>>,
    pub desk: Desk,
    pub strangers: Mutex<Vec<Stranger>>,
    /// For the settings.
    pub changed: Mutex<Vec<Changed>>,
    pub flash: Mutex<Option<(String, Duration)>>,
    /// Only the cooling loop may turn this request into a fan duty.
    pub calibration: Mutex<Calibration>,
    pub stream: Mutex<crate::lighting::Stream>,
    pub blocked: AtomicBool,
    /// A service launched in read-only mode must never apply settings to a device.
    pub read_only: AtomicBool,
    /// Somebody else changes the duties, so perhaps iCUE is there and nobody has noticed.
    pub is_suspicious: AtomicBool,
    refreshing: Mutex<Signals>,
    recovered: Mutex<Option<Recovered>>,
    /// Share each immutable report, including its sensor list, across cooling, lighting
    /// and state readers. Keep discovery order for the unqualified sensor names.
    coolers: Mutex<Vec<Arc<Report>>>,
    /// A healthy liquid loop cannot prove that a silent loop is also cool.
    seen_coolants: Mutex<BTreeMap<String, Duration>>,
    hot_limits: Mutex<BTreeMap<String, (Duration, f64)>>,
    /// Everything that is measured, put together once whenever something of it is new: lights ask for it with every frame.
    everything: Mutex<Arc<Sample>>,
    /// By what they are about, and the device if they are about one.
    alerts: Mutex<BTreeMap<(&'static str, String), Alert>>,
}

impl Hub {
    pub fn new(clock: Clock, log: Arc<dyn Log>, consent: Consent) -> Self {
        // The first settings read may outlive the startup budget. A pending rescue does not override a refusal.
        let mut initial = NoCueConfig::default();
        if let Some(known) = consent.known() {
            Consent::restore_answers(&mut initial, &known);
        }
        Self {
            clock,
            devices_running: Arc::default(),
            log,
            settings: Mutex::new(Settings { config: Arc::new(initial), usable: false, problem: None }),
            scenes: Default::default(),
            stage: Default::default(),
            moment: Box::new(scenes::moment),
            consent,
            session: platform::active_session,
            external: Default::default(),
            lights: Default::default(),
            lamps: Default::default(),
            screens: Default::default(),
            meters: Default::default(),
            keys: Default::default(),
            desk: Default::default(),
            strangers: Default::default(),
            changed: Default::default(),
            flash: Default::default(),
            calibration: Default::default(),
            stream: Default::default(),
            blocked: AtomicBool::new(false),
            read_only: AtomicBool::new(false),
            is_suspicious: AtomicBool::new(false),
            refreshing: Default::default(),
            recovered: Mutex::default(),
            coolers: Default::default(),
            seen_coolants: Default::default(),
            hot_limits: Default::default(),
            everything: Default::default(),
            alerts: Default::default(),
        }
    }
    pub fn connected(&self, kind: DeviceKind, identity: &DeviceIdentity, zones: &[LedZone]) -> DeviceState {
        DeviceState {
            kind,
            id: identity.id.clone(),
            parent: None,
            name: identity.name.clone(),
            firmware: identity.firmware.clone(),
            is_tested: identity.is_tested,
            connected: true,
            problem: None,
            needs_consent: false,
            cooling: None,
            zones: zones.to_vec(),
            options: vec![],
            keys: vec![],
        }
    }

    pub fn missing(&self, kind: DeviceKind, id: &str, name: &str) -> DeviceState {
        DeviceState {
            kind,
            id: id.into(),
            parent: None,
            name: name.into(),
            firmware: None,
            is_tested: true,
            connected: false,
            problem: Some("Check the connection and close other control software.".into()),
            needs_consent: false,
            cooling: None,
            zones: vec![],
            options: vec![],
            keys: vec![],
        }
    }

    /// Publish the alarm before the write. If it fails there may never be a complete report for this sample.
    pub fn hot(&self, id: &str, limit: f64) {
        lock(&self.hot_limits).insert(id.to_owned(), (self.clock.now(), limit));
    }

    /// Everything that a curve of this cooler may follow. "cooler.coolant" and the like are its own. One without coolant gets the hottest that any
    /// cooler has: nobody knows whose radiator its fans blow at.
    pub fn sample(&self, id: &str, has_coolant: bool, own: &Readings) -> Sample {
        let mut sample = self.others(own.at);
        let coolers = lock(&self.coolers).clone();
        // Our own read may have taken almost two seconds. Check other readings at decision time.
        let now = self.clock.now();
        for (part, name, kind, value) in &own.list {
            sample.add(format!("cooler.{part}"), name, *kind, *value);
            sample.add(format!("{id}/{part}"), name, *kind, *value);
        }
        // Even a meter-only block may be the source a radiator's fans must follow.
        sample.other_coolants.remove(id);
        let mut has_other_coolant = !sample.other_coolants.is_empty();
        for report in coolers {
            if report.id == id || now.saturating_sub(report.readings.at) >= FRESH {
                continue;
            }
            for (part, name, kind, value) in &report.readings.list {
                sample.add(format!("{}/{part}", report.id), name, *kind, *value);
            }
            has_other_coolant |= report.readings.has(ids::COOLANT);
            if let Some(coolant) = report.readings.coolant() {
                sample.other_coolants.insert(report.id.clone(), coolant);
            }
        }
        for (source, &(at, limit)) in lock(&self.hot_limits).iter() {
            if source != id && now.saturating_sub(at) < FRESH {
                sample.hot_limits.insert(source.clone(), limit);
            }
        }
        if !has_coolant {
            // The engine holds briefly and falls back to the chips when this composite reading is incomplete.
            // A missing source gets a minute to return. After that, explicitly warn while using the remaining one.
            let mut seen = lock(&self.seen_coolants);
            for source in sample.other_coolants.keys() {
                seen.insert(source.clone(), now);
            }
            let mut incomplete = false;
            seen.retain(|source, at| {
                if source != id && !sample.other_coolants.contains_key(source) {
                    if self.consent.retired(source) {
                        return false;
                    }
                    sample.missing_coolant = true;
                    incomplete |= now.saturating_sub(*at) < ms(60_000);
                }
                true
            });
            if has_other_coolant {
                let hottest = sample.hottest_elsewhere().filter(|_| !incomplete);
                sample.add(ids::COOLANT.into(), "Coolant", SensorKind::Temperature, hottest);
            }
        }
        sample
    }

    /// What does not come from a cooler: the sensors of the PC, and power supplies.
    fn others(&self, at: Duration) -> Sample {
        let external = lock(&self.external).clone();
        let mut sample = Sample { sensors: SensorSnapshot { at, ..Default::default() }, info: external.info.clone(), ..Default::default() };
        if self.clock.now().checked_sub(external.sensors.at).is_some_and(|age| age < ms(2000)) {
            sample.sensors.values.extend(
                external
                    .sensors
                    .values
                    .iter()
                    .filter(|(id, v)| !id.starts_with("cooler.") && v.is_finite())
                    .map(|(id, v)| (id.clone(), *v)),
            );
        }
        nocue_core::sensor::add_chip_max(&mut sample.info, &mut sample.sensors.values);
        for (id, (_, readings)) in lock(&self.meters).iter() {
            let is_fresh = self.clock.now().saturating_sub(readings.at) < FRESH;
            if is_fresh && let Some(coolant) = readings.coolant() {
                sample.other_coolants.insert(id.clone(), coolant);
            }
            for (part, name, kind, value) in &readings.list {
                sample.add(format!("{id}/{part}"), name, *kind, value.filter(|_| is_fresh));
            }
        }
        sample
    }

    /// Puts everything together that is measured. Whoever has something new calls this.
    pub fn gather(&self) {
        let now = self.clock.now();
        let mut sample = self.others(now);
        let coolers = lock(&self.coolers).clone();
        // What everybody means by "the cooler".
        let first = coolers
            .iter()
            .position(|report| now.saturating_sub(report.readings.at) < FRESH && report.readings.coolant().is_some())
            .or_else(|| coolers.iter().position(|report| report.readings.has(ids::COOLANT)))
            .unwrap_or_default();
        for (at, report) in coolers.iter().enumerate() {
            let is_fresh = now.saturating_sub(report.readings.at) < FRESH;
            for (part, name, kind, value) in &report.readings.list {
                let value = value.filter(|_| is_fresh);
                if at == first {
                    sample.add(format!("cooler.{part}"), name, *kind, value);
                }
                // Also if there is only this one: whoever has chosen it by its id does not lose it when another one is unplugged.
                sample.add(format!("{}/{part}", report.id), name, *kind, value);
            }
        }
        *lock(&self.everything) = Arc::new(sample);
    }

    pub fn publish(&self, id: &str, report: SystemState, readings: Readings) {
        let has_reading = readings.coolant().is_some();
        let next = Arc::new(Report { id: id.into(), state: report, readings });
        let (now, name) = (next.state.cooling, next.state.devices.first().map(|d| d.name.clone()));
        let before = {
            let mut coolers = lock(&self.coolers);
            match coolers.iter_mut().find(|report| report.id == id) {
                Some(report) => std::mem::replace(report, next).state.cooling,
                None => {
                    coolers.push(next);
                    CoolingStatus::default()
                }
            }
        };
        if has_reading {
            lock(&self.hot_limits).remove(id);
        }
        self.gather();
        if before != now && !self.blocked.load(SeqCst) {
            let what = match now {
                CoolingStatus::Normal => "Following the active profile.",
                CoolingStatus::Critical | CoolingStatus::Failsafe => "Everything has to run at full speed.",
                CoolingStatus::Disconnected | CoolingStatus::Blocked => "Unavailable or released.",
            };
            self.log.event(&format!("Cooling {now:?}{}. {what}", name.map(|name| format!(", {name}")).unwrap_or_default()));
        }
    }

    pub fn sensors(&self) -> Arc<Sample> {
        lock(&self.everything).clone()
    }

    pub fn alert(&self, key: &'static str, alert: Option<Alert>) {
        self.alert_of("", key, alert);
    }

    pub fn allows_calibration(&self) -> bool {
        !self.blocked.load(SeqCst)
            && !self.is_suspicious.load(SeqCst)
            && !lock(&self.alerts).values().any(|a| a.level >= AlertLevel::Warning)
    }

    /// About one device. Each has its own.
    pub fn alert_of(&self, id: &str, key: &'static str, alert: Option<Alert>) {
        let alert = alert.map(|alert| Alert { device_id: (!id.is_empty()).then(|| id.into()), ..alert });
        let key = (key, id.to_owned());
        let old = {
            let mut map = lock(&self.alerts);
            if map.get(&key) == alert.as_ref() {
                return;
            }
            if let Some(a) = &alert { map.insert(key, a.clone()) } else { map.remove(&key) }
        };
        if let Some(a) = alert {
            if a.level >= AlertLevel::Warning {
                lock(&self.calibration).cancel();
            }
            self.log.event(&format!("{} - {}", a.code, a.message));
        } else if let Some(a) = old {
            self.log.event(&format!("Cleared {}.", a.code));
        }
    }

    fn recover(&self, source: Arc<NoCueConfig>, answers: Answers) -> Arc<NoCueConfig> {
        let mut cache = lock(&self.recovered);
        if let Some(kept) = &*cache
            && Arc::ptr_eq(&kept.source, &source)
            && kept.answers == answers
        {
            return kept.shown.clone();
        }
        let mut config = (*source).clone();
        Consent::restore_answers(&mut config, &answers);
        let shown = Arc::new(config);
        *cache = Some(Recovered { source, answers, shown: shown.clone() });
        shown
    }

    /// The app reviews and edits the same permissions that the cooling loops see.
    pub fn with_answers(&self, mut settings: Settings) -> Settings {
        if let Some(known) = self.consent.recovery_answers(&settings) {
            settings.config = self.recover(settings.config, known);
        }
        settings
    }

    /// Shows the loops the settings as they are now. Called after every change, and now and then in case one was missed.
    pub fn refresh(&self, store: &dyn SettingsStore) {
        // One at a time, or an older look could be published after a newer one. No loop ever waits for this lock.
        let mut signals = lock(&self.refreshing);
        let mut now = store.current();
        self.alert("settings", now.problem.clone());
        if let Some(known) = self.consent.recovery_answers(&now) {
            now.config = self.recover(now.config, known);
            // A loop may have returned a revoked cooler even while the disk was unavailable.
            self.consent.save(&*self.log);
        } else {
            *lock(&self.recovered) = None;
            self.consent.learn(&now.config, &*self.log);
        }
        let saved = now.config.clone();
        let moment = (self.moment)();
        let sample = self.sensors();
        let blocked = self.blocked.load(SeqCst);
        let fresh = !blocked && self.clock.now().saturating_sub(sample.sensors.at) < FRESH;
        let missing = Default::default();
        let values = if fresh { &sample.sensors.values } else { &missing };
        let worst = lock(&self.alerts).values().map(|alert| alert.level).max().max(blocked.then_some(AlertLevel::Warning));
        signals.observe(&saved.scenes, moment.now, values, worst);
        let on = saved.scenes_with(&self.stage.of((self.session)(), moment.now), moment, &signals);
        if !on.is_empty() {
            now.config = saved.with_scene_values(&on, |device, option, value| self.passes(device, option, Some(value))).into();
        }
        if now.config.cooling.profiles.iter().any(|profile| !profile.groups.is_empty()) {
            now.config = NoCueConfig::clone(&now.config).with_group_rules().into();
        }
        *lock(&self.scenes) = on.iter().map(|scene| scene.id.clone()).collect();
        *lock(&self.settings) = now;
    }

    /// Whether a device that is there forgets this option by itself, so that a scene may change it.
    pub fn is_passing(&self, device: &str, option: &str) -> bool {
        self.passes(device, option, None)
    }

    fn passes(&self, device: &str, option: &str, value: Option<&OptionValue>) -> bool {
        let says = |state: &DeviceState| {
            state.id == device && scene_option(state, option).is_some_and(|known| value.is_none_or(|value| known.kind.fits(value)))
        };
        [&self.lamps, &self.screens, &self.keys].into_iter().any(|job| lock(job).values().any(says))
            || lock(&self.meters).values().any(|(state, _)| says(state))
            || lock(&self.coolers).iter().any(|report| report.state.devices.iter().any(says))
    }

    /// What a look at the coolers has shown. `others`: at those that noCUE does not control. `is_owed`: one may depend on noCUE.
    pub fn looked_after(&self, others: bool, result: Handback, is_owed: bool) {
        match result {
            Handback::Done { rescued } => {
                if rescued {
                    self.log.event("A cooler was in software mode and nobody controlled it. Handed it back, and it has confirmed that.");
                }
                self.alert("others", None);
            }
            Handback::Controlled | Handback::NoCooler => self.alert("others", None),
            Handback::Listening => return,
            // It may be the same one, and then somebody has said so already.
            Handback::Failed if others && lock(&self.alerts).keys().any(|(key, _)| *key == "release") => {}
            Handback::Failed if others => {
                let message = "Could not confirm that the other cooler looks after itself. Check it now.";
                self.alert("others", Some(Alert::new("other-cooler", AlertLevel::Critical, message)));
            }
            Handback::Failed if is_owed => self.alert("release", Some(release_failed())),
            Handback::Failed => {}
        }
        if result != Handback::Failed {
            // For those that noCUE controls their own loops answer.
            let is_answered = |id: &str| !others || id.is_empty();
            let ids: Vec<_> =
                lock(&self.alerts).keys().filter(|(key, id)| *key == "release" && is_answered(id)).map(|(_, id)| id.clone()).collect();
            for id in ids {
                self.alert_of(&id, "release", None);
            }
        }
    }

    /// The same for the cooler that somebody has just let go of.
    pub fn looked_after_one(&self, id: &str, result: Handback) {
        match result {
            Handback::Failed => self.alert_of(id, "release", Some(release_failed())),
            Handback::Listening => {}
            Handback::Done { .. } | Handback::Controlled | Handback::NoCooler => {
                self.alert_of(id, "release", None);
                self.alert("release", None);
            }
        }
    }

    pub fn capture(&self) -> Arc<SystemState> {
        let mut report;
        if self.blocked.load(SeqCst) {
            report = SystemState { cooling: CoolingStatus::Blocked, ..Default::default() };
            report.alerts.push(Alert::new(
                "icue-running",
                AlertLevel::Warning,
                "Right-click the iCUE tray icon and choose Quit so iCUE can return control to your devices.",
            ));
        } else {
            let coolers = lock(&self.coolers).clone();
            report = SystemState::default();
            report.calibrating_fan = lock(&self.calibration).current(self.clock.now(), (self.session)());
            for state in coolers.iter().map(|report| &report.state) {
                report.cooling = worst(report.cooling, state.cooling);
                report.channels.extend(state.channels.iter().cloned());
                report.devices.extend(state.devices.iter().cloned());
                if report.active_profile_id.is_empty() {
                    report.active_profile_id.clone_from(&state.active_profile_id);
                }
            }
            let sample = self.sensors();
            if self.clock.now().saturating_sub(sample.sensors.at) < FRESH {
                report.values.clone_from(&sample.sensors.values);
            }
            report.sensors.clone_from(&sample.info);
            for job in [&self.screens, &self.lamps, &self.keys] {
                lock(job).values().for_each(|device| add_job(&mut report.devices, device));
            }
            lock(&self.meters).values().for_each(|(device, _)| add_job(&mut report.devices, device));
            report.strangers.clone_from(&lock(&self.strangers));
        }
        report.alerts.extend(lock(&self.alerts).values().cloned());
        if report.cooling != CoolingStatus::Blocked
            && report.alerts.iter().any(|alert| matches!(alert.code.as_str(), "release-failed" | "other-cooler"))
        {
            for id in self.consent.outstanding() {
                if !report.devices.iter().any(|device| device.id == id && device.connected) {
                    let mut alert = Alert::new(
                        "handback-pending",
                        AlertLevel::Critical,
                        "A missing cooler may still need noCUE. Check its connection before confirming that you removed it.",
                    );
                    alert.device_id = Some(id);
                    report.alerts.push(alert);
                }
            }
        }
        report.scenes.clone_from(&lock(&self.scenes));
        Arc::new(report)
    }
}

/// One device can have several jobs: a cooler has lights, a mouse has lights and a battery. For the user it is one. What it is and what it is
/// called comes from the first of them.
fn add_job(devices: &mut Vec<DeviceState>, job: &DeviceState) {
    let Some(device) = devices.iter_mut().find(|device| device.id == job.id) else {
        devices.push(job.clone());
        return;
    };
    device.connected |= job.connected;
    device.zones.extend(job.zones.iter().cloned());
    device.options.extend(job.options.iter().cloned());
    device.keys.extend(job.keys.iter().cloned());
    device.problem = device.problem.take().or_else(|| job.problem.clone());
    device.firmware = device.firmware.take().or_else(|| job.firmware.clone());
    device.parent = device.parent.take().or_else(|| job.parent.clone());
}

/// The one that matters most to somebody who looks at only one of them.
fn worst(a: CoolingStatus, b: CoolingStatus) -> CoolingStatus {
    let rank = |status| match status {
        CoolingStatus::Critical => 4,
        CoolingStatus::Failsafe => 3,
        CoolingStatus::Blocked => 2,
        CoolingStatus::Normal => 1,
        CoolingStatus::Disconnected => 0,
    };
    if rank(b) > rank(a) { b } else { a }
}

fn release_failed() -> Alert {
    Alert::new("release-failed", AlertLevel::Critical, "Could not confirm onboard cooling. Check the cooler now.")
}
