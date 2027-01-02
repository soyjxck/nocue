// SPDX-License-Identifier: GPL-3.0-or-later
//! A pretend service. Time moves only when told to, so pictures and tests are the same every time.

use std::{
    f64::consts::TAU,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use nocue_core::{
    config::{ConfigRules, NoCueConfig, RuleKind},
    cooling::ProfileCatalog,
    device::{ChannelKind, CoolingChannel, LedShape, LedZone, MIN_PUMP_PERCENT},
    ipc::{MediaItem, Reply, Request, Response, ServiceClient, ServiceEvent, ServiceInfo},
    scene::{Chosen, Cued, Moment, Signals, scene_option},
    sensor::{SensorInfo, SensorKind, Values, ids},
    state::{Alert, AlertLevel, ChannelState, CoolingStatus, DeviceKind, DeviceState, SystemState},
};
use nocue_engine::{Catalog, Rules};

use super::{
    builds::{self, Build},
    data, full,
};

pub const COOLER: &str = "commander-core:DEMO";
pub const MEMORY: &str = "corsair-memory";
const SCREEN: &str = "elite-lcd:DEMO";
/// As the real service says it.
pub const SILENT: &str = "The pump does not say how fast it runs, so everything runs at full speed. Check that it runs.";
const ABSENT: &str = "The noCUE service is unavailable. Check that it is running.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Normal,
    FirmwareMouse,
    FirmwarePaused,
    SmallCooler,
    IcueRunning,
    TooHot,
    PumpStopped,
    /// It may run, but doesn't say how fast.
    PumpSilent,
    Failsafe,
    NoCooler,
    /// Only the memory is from Corsair.
    OnlyMemory,
    /// Nobody has said yet where the fans are.
    FirstStart,
    /// One that nobody has tried with noCUE, so it asks first.
    NewCooler,
    Troubles,
    NoService,
    WrongVersion,
}

/// Whose PC it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pc {
    /// One cooler with its screen, and memory with lights.
    #[default]
    Small,
    /// Everything that `full.rs` describes.
    Full,
    /// One of those in `builds.rs`.
    Built(&'static Build),
}

type Listener = Arc<dyn Fn(ServiceEvent) + Send + Sync>;

pub struct DemoService(Mutex<Inside>);

struct Inside {
    pc: Pc,
    case: Case,
    config: Arc<NoCueConfig>,
    media: Vec<(MediaItem, Vec<u8>)>,
    is_connected: bool,
    listener: Option<Listener>,
    seconds: u32,
    coolant: f64,
    duty: [f64; full::FANS + 1],
    /// What the user's programs ask for.
    cued: Vec<Cued>,
    signals: Signals,
    /// The next changes are refused with this text.
    refusal: Option<String>,
    /// Everything that was asked, in order. Lets tests see how many calls a drag made.
    asked: Vec<Request>,
}

impl DemoService {
    pub fn on(pc: Pc, case: Case) -> Self {
        Self(Mutex::new(Inside {
            pc,
            case,
            config: Arc::new(match pc {
                Pc::Small if case == Case::FirstStart => NoCueConfig { groups: Vec::new(), ..data::config() },
                Pc::Small => data::config(),
                Pc::Full => full::config(),
                Pc::Built(build) => builds::config(build),
            }),
            media: Vec::new(),
            is_connected: case != Case::NoService,
            listener: None,
            seconds: 0,
            coolant: if case == Case::TooHot { 55.4 } else { 31.6 },
            duty: [f64::NAN; full::FANS + 1],
            cued: Vec::new(),
            signals: Signals::default(),
            refusal: None,
            asked: Vec::new(),
        }))
    }

    fn inside(&self) -> MutexGuard<'_, Inside> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn say(&self, event: ServiceEvent) {
        // Never while anything is locked: the listener may ask something right away.
        let listener = self.inside().listener.clone();
        if let Some(listener) = listener {
            listener(event);
        }
    }

    /// One second passes, and is reported like the real service does.
    pub fn advance(&self) {
        let state = {
            let mut inside = self.inside();
            inside.seconds += 1;
            inside.is_connected.then(|| inside.report())
        };
        if let Some(state) = state {
            self.say(ServiceEvent::State(Arc::new(state)));
        }
    }

    /// Something happens to the cooler, or is over.
    pub fn turn_to(&self, case: Case) {
        self.inside().case = case;
    }

    pub fn connect(&self, is_connected: bool) {
        self.inside().is_connected = is_connected;
        self.say(if is_connected { ServiceEvent::Connected } else { ServiceEvent::Disconnected });
    }

    /// Changes are refused from now on, or accepted again.
    pub fn refuse(&self, reason: Option<&str>) {
        self.inside().refusal = reason.map(Into::into);
    }

    pub fn add_samples(&self) {
        let mut inside = self.inside();
        for (name, content, frames) in data::PICTURES {
            inside.add(name, content.to_vec(), frames);
        }
    }
}

/// For looking behind the scenes.
#[cfg(test)]
impl DemoService {
    /// How things are right now, without time passing.
    pub fn state(&self) -> Arc<SystemState> {
        Arc::new(self.inside().report())
    }

    pub fn config(&self) -> Arc<NoCueConfig> {
        self.inside().config.clone()
    }

    pub fn set_config(&self, change: impl FnOnce(&mut NoCueConfig)) {
        let config = {
            let mut inside = self.inside();
            change(Arc::make_mut(&mut inside.config));
            inside.config.clone()
        };
        self.say(ServiceEvent::Config(config));
    }

    pub fn take_asked(&self) -> Vec<Request> {
        std::mem::take(&mut self.inside().asked)
    }
}

impl ServiceClient for DemoService {
    fn listen(&self, listener: Box<dyn Fn(ServiceEvent) + Send + Sync>) {
        let (case, is_connected) = {
            let mut inside = self.inside();
            inside.listener = Some(listener.into());
            (inside.case, inside.is_connected)
        };
        self.say(match case {
            Case::WrongVersion => ServiceEvent::VersionMismatch,
            _ if is_connected => ServiceEvent::Connected,
            _ => ServiceEvent::Disconnected,
        });
    }

    fn call(&self, request: Request, file: Option<Vec<u8>>) -> Result<Reply, String> {
        let mut inside = self.inside();
        if !inside.is_connected || inside.case == Case::WrongVersion {
            return Err(ABSENT.into());
        }
        inside.asked.push(request.clone());
        let before = inside.config.clone();
        let mut config = NoCueConfig::clone(&before);
        let response = match request {
            Request::Info => Response::Info(ServiceInfo {
                version: env!("CARGO_PKG_VERSION").into(),
                read_only: false,
                memory_driver_installed: inside.case != Case::Troubles,
            }),
            Request::Config => Response::Config(config),
            Request::ListMedia => Response::Media(inside.media.iter().map(|(item, _)| item.clone()).collect()),
            Request::GetMedia { id } => {
                let file = inside.media.iter().find(|(item, _)| item.id == id).map(|(_, file)| file.clone());
                return file.map(|file| (Response::File, Some(file))).ok_or_else(|| "That picture is no longer in the library.".into());
            }
            Request::Diagnostics => {
                Response::Text("noCUE 0.1.0\nCooling Normal, channels 7, devices 3\nMemory driver installed true".into())
            }
            _ if inside.refusal.is_some() => return Err(inside.refusal.clone().unwrap_or_default()),
            Request::AddMedia { name } => {
                let frames = if name.to_ascii_lowercase().ends_with(".gif") { 24 } else { 1 };
                Response::Added(inside.add(&name, file.unwrap_or_default(), frames))
            }
            Request::DeleteMedia { id } | Request::DiscardMedia { id } => {
                inside.media.retain(|(item, _)| item.id != id);
                Response::Done
            }
            Request::PauseFirmware(_) | Request::ResumeFirmware(_) | Request::ClearFirmwarePause(_) => {
                Response::Error("Firmware updates are off in the demo.".into())
            }
            Request::StreamZone { .. } | Request::Identify { .. } | Request::Hands(_) => Response::Done,
            Request::CloseIcue | Request::ForgetAbsent(_) => Response::Error("Unavailable in the demo.".into()),
            Request::CalibrateFan { .. } => {
                return Err("Active calibration needs a connected fan. The demo shows simulated readings.".into());
            }
            Request::SetCooling(cooling) => {
                config.cooling = cooling;
                inside.store(config)
            }
            Request::Adjust(change) => {
                change.apply(&mut config);
                inside.store(config)
            }
            Request::SetLighting(lighting) => {
                config.lighting = lighting;
                inside.store(config)
            }
            Request::SetScreen(screen) => {
                config.screen = screen;
                inside.store(config)
            }
            Request::SetScreenOf { device_id, config: own } => {
                match own {
                    Some(own) => config.screens.insert(device_id, own),
                    None => config.screens.remove(&device_id),
                };
                inside.store(config)
            }
            Request::SetDevice { device_id, config: own } => {
                match own {
                    Some(own) => config.devices.insert(device_id, own),
                    None => config.devices.remove(&device_id),
                };
                inside.store(config)
            }
            Request::SetGeneral(general) => {
                config.general = general;
                inside.store(config)
            }
            Request::SetGroups(groups) => {
                config.groups = groups;
                inside.store(config)
            }
            Request::SetScenes(scenes) => {
                config.scenes = scenes;
                inside.store(config)
            }
            Request::ChooseScene(id) => {
                config.scene = Chosen { id, at: inside.moment().now };
                inside.store(config)
            }
            Request::CuedSince(scenes) => {
                inside.cued = scenes;
                Response::Done
            }
            Request::Cued(scenes) => {
                let now = inside.moment().now;
                let since = |id: &String| inside.cued.iter().find(|cued| cued.id == *id).map_or(now, |cued| cued.since);
                inside.cued = scenes.into_iter().map(|id| Cued { since: since(&id), id }).collect();
                Response::Done
            }
            Request::Restore(backup) => inside.store(backup),
            Request::RestoreIfUnchanged(backup) => {
                if file.as_deref() != Some(Rules.to_json(&config).as_bytes()) {
                    return Err(nocue_core::ipc::RESTORE_CONFLICT.into());
                }
                inside.store(backup)
            }
        };
        Ok((response, None))
    }

    fn close(&self) {
        self.inside().listener = None;
    }
}

impl Inside {
    fn add(&mut self, name: &str, content: Vec<u8>, frame_count: usize) -> MediaItem {
        let id = format!("{:032x}", self.media.len() + 1);
        let item = MediaItem { id, name: name.into(), width: 480, height: 480, frame_count, bytes: content.len() as u64 };
        self.media.push((item.clone(), content));
        item
    }

    /// By the same rules as the real one, so that the app is tested against answers that differ from what it asked for.
    fn store(&mut self, config: NoCueConfig) -> Response {
        self.config = Arc::new(Rules::new().normalize(config));
        Response::Config(NoCueConfig::clone(&self.config))
    }

    /// It is noon when the demo begins.
    fn moment(&self) -> Moment {
        let elapsed = 12 * 3600 + u64::from(self.seconds);
        Moment {
            now: 1_800_000_000_000 + u64::from(self.seconds) * 1000,
            second: (elapsed % 86_400) as u32,
            weekday: ((1 + elapsed / 86_400) % 7) as u8,
        }
    }

    /// With whatever the scenes change that are on.
    fn report(&mut self) -> SystemState {
        let usual = self.config.clone();
        let moment = self.moment();
        let on = usual.scenes_with(&self.cued, moment, &self.signals);
        let scenes = on.iter().map(|scene| scene.id.clone()).collect();
        // The simulated drivers only report their settings. Apply temporary values to
        // those reports once the device has said which options it supports.
        self.config = Arc::new(usual.with_scenes(&on, |_, _| false));
        let mut state = SystemState { scenes, ..self.measure() };
        for scene in on {
            for device in &mut state.devices {
                let Some(options) = scene.options.get(&device.id) else { continue };
                for (id, value) in options {
                    if scene_option(device, id).is_some_and(|option| option.kind.fits(value))
                        && let Some(option) = device.options.iter_mut().find(|o| o.id == *id)
                    {
                        option.value.clone_from(value);
                    }
                }
            }
        }
        self.signals.observe(&usual.scenes, moment.now, &state.values, state.alerts.iter().map(|alert| alert.level).max());
        self.config = usual;
        state
    }

    fn measure(&mut self) -> SystemState {
        let seconds = f64::from(self.seconds);
        if self.pc == Pc::Full && !matches!(self.case, Case::IcueRunning | Case::NoCooler) {
            return full::measure(seconds, self.case, &self.config, &mut self.duty);
        }
        if let Pc::Built(build) = self.pc {
            return builds::measure(seconds, build, &self.config);
        }
        let wave = |period: f64, shift: f64| ((seconds + shift) * TAU / period).sin();
        let hot = self.case == Case::TooHot;
        let is_busy = if self.seconds % 97 < 9 { 22.0 } else { 0.0 };
        let cpu_load = (if hot {
            93.0 + 5.0 * wave(13.0, 0.0)
        } else {
            14.0 + 6.0 * wave(83.0, 0.0) + 5.0 * wave(29.0, 4.0) + 4.0 * wave(7.0, 0.0) + is_busy
        })
        .clamp(1.0, 100.0);
        let gpu_load =
            (if hot { 98.0 + 2.0 * wave(9.0, 0.0) } else { 6.0 + 4.0 * wave(61.0, 0.0) + 3.0 * wave(17.0, 0.0) }).clamp(0.0, 100.0);
        self.coolant += ((if hot { 57.0 } else { 30.4 + cpu_load * 0.09 }) + 0.5 * wave(140.0, 0.0) - self.coolant) * 0.03;

        let mut values: Values = [
            (ids::CPU_TEMPERATURE, (self.coolant + 11.0 + cpu_load * (if hot { 0.27 } else { 0.42 }) + wave(5.0, 0.0)).min(98.0).round()),
            (ids::CPU_LOAD, cpu_load.round()),
            (ids::GPU_TEMPERATURE, ((if hot { 71.0 } else { 38.0 }) + 1.6 * wave(120.0, 0.0) + gpu_load * 0.08).round()),
            (ids::GPU_LOAD, gpu_load.round()),
            (ids::GPU_POWER, (31.0 + gpu_load * 3.4).round()),
            (ids::MEMORY_LOAD, (41.0 + wave(200.0, 0.0)).round()),
        ]
        .map(|(id, value)| (id.to_string(), value))
        .into();
        let mut sensors = vec![
            SensorInfo::new(ids::CPU_LOAD, "CPU load", SensorKind::Load),
            SensorInfo::new(ids::MEMORY_LOAD, "Memory load", SensorKind::Load),
            SensorInfo::new(ids::CPU_TEMPERATURE, "CPU package", SensorKind::Temperature),
            SensorInfo::new(ids::GPU_TEMPERATURE, "GPU temperature", SensorKind::Temperature),
            SensorInfo::new(ids::GPU_LOAD, "GPU load", SensorKind::Load),
            SensorInfo::new(ids::GPU_POWER, "GPU power", SensorKind::Power),
            SensorInfo::new(ids::COOLANT, "Coolant", SensorKind::Temperature),
            // With a single cooler there is only one coolant that anybody could mean, so it isn't there by the cooler's id as well.
            SensorInfo::new(ids::COOLER_PROBE, "External probe", SensorKind::Temperature),
        ];
        match self.case {
            Case::IcueRunning => {
                let text = "Right-click the iCUE tray icon and choose Quit so iCUE can return control to your devices.";
                return SystemState {
                    cooling: CoolingStatus::Blocked,
                    alerts: vec![Alert::new("icue-running", AlertLevel::Warning, text)],
                    ..Default::default()
                };
            }
            _ if self.is_left_alone() => {
                let control = self.config.devices.get(COOLER).and_then(|own| own.control);
                let cooler = DeviceState {
                    is_tested: self.case != Case::NewCooler,
                    needs_consent: self.case == Case::NewCooler && control.is_none(),
                    ..found(DeviceKind::Cooler, COOLER, "H150i ELITE LCD XT", None, Vec::new())
                };
                sensors.retain(|s| ![ids::COOLANT, ids::COOLER_PROBE].contains(&s.id.as_str()));
                return SystemState { values, sensors, devices: vec![cooler, memory()], ..Default::default() };
            }
            Case::OnlyMemory => {
                sensors.retain(|s| ![ids::COOLANT, ids::COOLER_PROBE].contains(&s.id.as_str()));
                return SystemState { values, sensors, devices: vec![memory()], ..Default::default() };
            }
            Case::NoCooler => {
                return SystemState {
                    values,
                    sensors,
                    devices: vec![missing(DeviceKind::Cooler, "Commander Core"), memory()],
                    ..Default::default()
                };
            }
            _ => {}
        }

        if self.case != Case::Failsafe {
            values.insert(ids::COOLANT.into(), (self.coolant * 10.0).round() / 10.0);
        }
        if self.case != Case::SmallCooler {
            values.insert(ids::COOLER_PROBE.into(), ((27.8 + 0.4 * wave(90.0, 0.0)) * 10.0).round() / 10.0);
        }
        if self.case == Case::Troubles {
            values.remove(ids::GPU_TEMPERATURE);
        }
        let status = match self.case {
            Case::TooHot | Case::PumpStopped | Case::PumpSilent => CoolingStatus::Critical,
            Case::Failsafe => CoolingStatus::Failsafe,
            _ => CoolingStatus::Normal,
        };
        let catalog = Catalog::new();
        let config = NoCueConfig::clone(&self.config).with_group_rules();
        let profile = catalog.resolve(&config.cooling);
        nocue_core::sensor::add_chip_max(&mut sensors, &mut values);
        let mut channels = Vec::new();
        for index in 0..=(if self.case == Case::SmallCooler { 3u8 } else { 6 }) {
            let is_pump = index == 0;
            let kind = if is_pump { ChannelKind::Pump } else { ChannelKind::Fan };
            let key = index.to_string();
            let rule = profile.rule(COOLER, &CoolingChannel { index, key: key.clone(), kind, name: String::new(), tells_duty: true });
            // What a sensor that is gone is replaced by.
            let sensor = if values.contains_key(&rule.sensor_id) { rule.sensor_id.as_str() } else { ids::COOLANT };
            let (duty, follows) = match rule.kind {
                _ if status != CoolingStatus::Normal => (100, None),
                RuleKind::Fixed => (rule.fixed_percent, None),
                RuleKind::Rpm => (super::rpm_duty(rule.target_rpm, 310.0, 17.4), None),
                RuleKind::Curve => (values.get(sensor).map_or(100, |t| catalog.evaluate(&rule.points, *t)), Some(sensor.to_string())),
            };
            let duty = if is_pump { duty.max(MIN_PUMP_PERCENT) } else { duty };
            // Real fans take a few seconds to get there, and no two are quite alike.
            let turning = &mut self.duty[usize::from(index)];
            *turning = if turning.is_nan() { duty.into() } else { *turning + (f64::from(duty) - *turning) * 0.35 };
            let rpm = match (is_pump, *turning) {
                (true, _) if self.case == Case::PumpStopped => 0.0,
                (true, turning) => 780.0 + turning * 20.6,
                (false, turning) if turning < 1.0 => 0.0,
                (false, _) if self.case == Case::Troubles && index == 5 => 0.0,
                (false, turning) => 310.0 + turning * 17.4 + (f64::from(index) * 37.0 % 23.0 - 11.0) * 2.0,
            };
            let rpm = if rpm > 0.0 { ((rpm + 6.0 * wave(6.0, f64::from(index) * 3.0)) / 10.0).round() * 10.0 } else { 0.0 };
            let name = if is_pump { "Pump".to_string() } else { format!("Fan {index}") };
            let sensor = if is_pump { ids::PUMP_RPM.to_string() } else { ids::fan_rpm(index) };
            let is_silent = is_pump && self.case == Case::PumpSilent;
            if !is_silent {
                values.insert(sensor.clone(), rpm);
            }
            sensors.push(SensorInfo::new(sensor, name.clone(), SensorKind::Speed));
            let (rpm, duty) = ((!is_silent).then_some(rpm as u16), Some(duty));
            channels.push(ChannelState { device_id: COOLER.into(), index, key, kind, name, rpm, duty, target: duty, follows });
        }
        SystemState {
            cooling: status,
            active_profile_id: profile.id,
            devices: self.devices(&channels, status),
            channels,
            sensors,
            values,
            alerts: self.alerts(),
            ..Default::default()
        }
    }

    /// The user doesn't want noCUE to control it, or hasn't said yet that it may.
    fn is_left_alone(&self) -> bool {
        let control = self.config.devices.get(COOLER).and_then(|own| own.control);
        !matches!(self.case, Case::IcueRunning | Case::NoCooler) && !control.unwrap_or(self.case != Case::NewCooler)
    }

    fn devices(&self, channels: &[ChannelState], status: CoolingStatus) -> Vec<DeviceState> {
        let ring = |id: &str, name: &str, offset, count| zone(id, name, LedShape::Ring, offset, count);
        let fans = channels.iter().skip(1).enumerate();
        let zones =
            std::iter::once(ring("pump", "Pump", 0, 24)).chain(fans.map(|(i, c)| ring(&format!("fan{}", c.index), &c.name, 24 + i * 8, 8)));
        let cooler = |name: &str| DeviceState {
            cooling: Some(status),
            is_tested: self.case != Case::NewCooler,
            ..found(DeviceKind::Cooler, COOLER, name, Some("2.0.19"), zones.collect())
        };
        if self.case == Case::SmallCooler {
            return vec![
                cooler("H100i ELITE CAPELLIX"),
                missing(DeviceKind::Screen, "Elite LCD screen"),
                missing(DeviceKind::Lights, MEMORY),
            ];
        }
        let mut devices =
            vec![cooler("H150i ELITE LCD XT"), if self.case == Case::Troubles { missing(DeviceKind::Lights, MEMORY) } else { memory() }];
        // The real service stops reporting the screen while it is switched off.
        if self.config.screen.enabled {
            devices.push(found(DeviceKind::Screen, SCREEN, "Elite LCD screen", None, Vec::new()));
        }
        devices
    }

    fn alerts(&self) -> Vec<Alert> {
        match self.case {
            Case::TooHot => vec![Alert::new("coolant-critical", AlertLevel::Critical, "Coolant is too hot. Check the pump and fans.")],
            Case::PumpSilent => vec![Alert::new("pump-silent", AlertLevel::Critical, SILENT)],
            Case::PumpStopped => {
                vec![Alert::new("pump-stopped", AlertLevel::Critical, "The pump may have stopped. Shut the PC down and check it.")]
            }
            Case::Failsafe => {
                vec![Alert::new("cooling-failsafe", AlertLevel::Critical, "Cooling is at full speed. Check the sensors and settings.")]
            }
            Case::Troubles => vec![
                Alert::new("duty-conflict", AlertLevel::Warning, "Fan or pump speeds keep changing. Close other fan control software."),
                Alert::new(
                    "sensor-fallback",
                    AlertLevel::Warning,
                    "The GPU temperature is missing, so the fans follow the coolant instead.",
                ),
                Alert::new("media-error", AlertLevel::Warning, "Choose a different screen picture."),
            ],
            _ => Vec::new(),
        }
    }
}

/// One that is there and well, with nothing in it.
pub fn device() -> DeviceState {
    DeviceState {
        kind: DeviceKind::Cooler,
        id: String::new(),
        name: String::new(),
        firmware: None,
        is_tested: true,
        connected: true,
        problem: None,
        parent: None,
        needs_consent: false,
        cooling: None,
        zones: Vec::new(),
        options: Vec::new(),
        keys: Vec::new(),
    }
}

/// A fan that nobody knows anything about.
#[cfg(test)]
pub fn channel() -> ChannelState {
    ChannelState {
        device_id: String::new(),
        index: 1,
        key: "1".into(),
        kind: ChannelKind::Fan,
        name: String::new(),
        rpm: None,
        duty: None,
        target: None,
        follows: None,
    }
}

fn found(kind: DeviceKind, id: &str, name: &str, firmware: Option<&str>, zones: Vec<LedZone>) -> DeviceState {
    DeviceState { kind, id: id.into(), name: name.into(), firmware: firmware.map(Into::into), zones, ..device() }
}

pub fn zone(id: &str, name: &str, shape: LedShape, offset: usize, count: usize) -> LedZone {
    LedZone { id: id.into(), name: name.into(), shape, offset, count, places: Vec::new() }
}

fn memory() -> DeviceState {
    let strip = |i: usize| zone(&format!("dimm{}", i + 1), &format!("DIMM {}", i + 1), LedShape::Strip, i * 10, 10);
    found(DeviceKind::Lights, MEMORY, "Corsair DDR5 memory", Some("1.3"), vec![strip(0), strip(1)])
}

fn missing(kind: DeviceKind, family: &str) -> DeviceState {
    let problem = "Check the connection and close other control software.".to_string();
    DeviceState { connected: false, problem: Some(problem), ..found(kind, family, family, None, Vec::new()) }
}

#[cfg(test)]
#[test]
fn standard_demo_groups_sensors_screen_and_pump_fault() {
    let demo = DemoService::on(Pc::Small, Case::Normal);
    let config = demo.config();
    assert_eq!(config.groups.len(), 2);
    assert_eq!(config.groups[0].radiator_of.as_deref(), Some(COOLER));
    assert_eq!(config.groups[1].radiator_of, None);
    let state = demo.state();
    assert_eq!(state.channels.len(), 7);
    for group in &config.groups {
        assert_eq!(group.fans.len(), 3);
        for id in &group.fans {
            assert!(
                state
                    .channels
                    .iter()
                    .any(|c| c.kind == ChannelKind::Fan && nocue_core::config::channel_key(&c.device_id, &c.key) == *id && c.rpm.is_some())
            );
        }
    }
    assert!(state.devices.iter().any(|d| d.kind == DeviceKind::Screen && d.connected));
    assert!(state.devices.iter().any(|d| !d.zones.is_empty()));
    for id in [ids::CPU_TEMPERATURE, ids::GPU_TEMPERATURE, ids::COOLANT] {
        assert!(state.values.contains_key(id))
    }
    demo.turn_to(Case::PumpStopped);
    demo.advance();
    let state = demo.state();
    assert_eq!(state.cooling, CoolingStatus::Critical);
    assert!(state.alerts.iter().any(|a| a.code == "pump-stopped"));
}
