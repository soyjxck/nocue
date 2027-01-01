// SPDX-License-Identifier: GPL-3.0-or-later
//! A PC full of devices, to see whether the pages still make sense with them: a LINK hub with a pump and two radiators, another controller
//! for the case, lights everywhere, two screens, and a desk around it. The names and numbers are those of real products.

use std::f64::consts::TAU;

use nocue_core::{
    color::Rgb,
    config::{
        ChannelRule, CoolingConfig, CoolingProfile, DeviceConfig, EffectKind, EffectSettings, LightingConfig, NoCueConfig, RuleKind,
        ScreenConfig, ScreenFace, channel_key,
    },
    cooling::ProfileCatalog,
    device::{ChannelKind, CoolingChannel, LedShape, LedZone, MIN_PUMP_PERCENT, Place},
    option::{Choice, DeviceOption, OptionKind, OptionValue},
    sensor::{SensorInfo, SensorKind, Values, ids},
    state::{Alert, AlertLevel, ChannelState, CoolingStatus, DeviceKind, DeviceState, Stranger, SystemState},
};
use nocue_engine::Catalog;

use super::{
    data,
    service::{Case, SILENT},
};

pub const HUB: &str = "link:DEMO";
pub const CASE: &str = "commander-pro:DEMO";
pub const NODE: &str = "lighting-node:DEMO";
const MEMORY: &str = "corsair-memory";
pub const HUB_SCREEN: &str = "link-lcd:DEMO";
pub const BLOCK_SCREEN: &str = "xc7-lcd:DEMO";
pub const KEYBOARD: &str = "k70-rgb-pro:DEMO";
pub const MOUSE: &str = "dark-core-rgb-pro:DEMO";
pub const KATAR: &str = "mouse:DEMO-XT";
pub const HEADSET: &str = "virtuoso-rgb-xt:DEMO";
pub const POWER: &str = "hx1000i:DEMO";
/// Only there in the case with a cooler that nobody has tried.
pub const NEW: &str = "h100i-rgb-pro-xt:DEMO";

/// Nine on the hub, six on the other one.
pub const FANS: usize = 15;

/// The settings of somebody who has made this PC their own.
pub fn config() -> NoCueConfig {
    let fixed = |percent| ChannelRule { kind: RuleKind::Fixed, fixed_percent: percent, ..Default::default() };
    let everyday = CoolingProfile {
        id: data::OWN_PROFILE.into(),
        name: "Everyday".into(),
        built_in: false,
        pump: fixed(65),
        fans: data::curve(ids::COOLANT, &[(28.0, 25), (33.0, 35), (38.0, 55), (45.0, 100)]),
        overrides: [
            (CASE.to_string(), data::curve(ids::GPU_TEMPERATURE, &[(40.0, 25), (60.0, 45), (75.0, 80), (85.0, 100)])),
            (channel_key(HUB, &link_key(9)), fixed(60)),
        ]
        .into(),
        ..Default::default()
    };
    let effect = |kind, colors: &[Rgb]| EffectSettings { kind, colors: colors.to_vec(), speed: 40, ..Default::default() };
    let (blue, purple, pink) = (Rgb::new(0, 0x78, 0xFF), Rgb::new(0x9B, 0x2C, 0xFF), Rgb::new(0xFF, 0x2D, 0x87));
    let named = |name: Option<&str>, parts: &[(&str, &str)]| DeviceConfig {
        name: name.map(Into::into),
        parts: parts.iter().map(|(part, name)| ((*part).to_string(), (*name).to_string())).collect(),
        ..Default::default()
    };
    let front = [("1", "Front top"), ("2", "Front middle"), ("3", "Front bottom"), ("4", "Back")];
    let lit = [("port1.1", "Front top"), ("port1.2", "Front middle"), ("port1.3", "Front bottom")];
    let mut mouse = named(None, &[]);
    mouse.options.insert("dpi2".into(), OptionValue::Number(2400));
    NoCueConfig {
        cooling: CoolingConfig { active_profile_id: data::OWN_PROFILE.into(), profiles: vec![everyday], ..Default::default() },
        lighting: LightingConfig {
            brightness: 80,
            effect: effect(EffectKind::ColorWave, &[blue, purple, pink]),
            zone_overrides: [
                (KEYBOARD.to_string(), effect(EffectKind::RainbowWave, &[blue])),
                (format!("{HEADSET}/microphone"), effect(EffectKind::Static, &[pink])),
            ]
            .into(),
            ..Default::default()
        },
        screens: [(BLOCK_SCREEN.to_string(), ScreenConfig { face: ScreenFace::Clock, ..Default::default() })].into(),
        // Nobody has confirmed these two yet, and the owner has agreed to both.
        devices: [
            (HUB.to_string(), DeviceConfig { control: Some(true), ..Default::default() }),
            (
                CASE.to_string(),
                DeviceConfig {
                    control: Some(true),
                    options: [("case.port".into(), choice("port2"))].into(),
                    ..named(Some("Case fans"), &[&front[..], &lit[..]].concat())
                },
            ),
            (MOUSE.to_string(), mouse),
        ]
        .into(),
        ..Default::default()
    }
}

fn control(config: &NoCueConfig, device: &str) -> Option<bool> {
    config.devices.get(device)?.control
}

/// On the chain of a hub a place says nothing, so each fan goes by its own number.
fn link_key(index: u8) -> String {
    format!("chain-{index:02}")
}

/// How this PC is in this second. `duty` is where each fan has got to, because real ones take their time.
pub fn measure(second: f64, case: Case, config: &NoCueConfig, duty: &mut [f64]) -> SystemState {
    let wave = |period: f64, shift: f64| ((second + shift) * TAU / period).sin();
    let is_hot = case == Case::TooHot;
    let gpu = 58.0 + 4.0 * wave(140.0, 0.0) + 2.0 * wave(33.0, 5.0);
    let coolant = if is_hot { 54.2 } else { 34.6 } + 0.6 * wave(200.0, 0.0);
    let tenths = |value: f64| (value * 10.0).round() / 10.0;
    let mut values = Values::new();
    let mut sensors = Vec::new();
    let mut add = |id: String, name: &str, kind, value: Option<f64>| {
        values.extend(value.map(|value| (id.clone(), value)));
        sensors.push(SensorInfo::new(id, name, kind));
    };
    add(ids::CPU_TEMPERATURE.into(), "CPU package", SensorKind::Temperature, Some((61.0 + 5.0 * wave(41.0, 0.0)).round()));
    add(ids::CPU_LOAD.into(), "CPU load", SensorKind::Load, Some((34.0 + 9.0 * wave(29.0, 4.0)).round()));
    add(ids::GPU_TEMPERATURE.into(), "GPU temperature", SensorKind::Temperature, (case != Case::Troubles).then_some(gpu.round()));
    add(ids::GPU_LOAD.into(), "GPU load", SensorKind::Load, Some((71.0 + 8.0 * wave(61.0, 0.0)).round()));
    add(ids::GPU_POWER.into(), "GPU power", SensorKind::Power, Some((236.0 + 20.0 * wave(61.0, 0.0)).round()));
    add(ids::MEMORY_LOAD.into(), "Memory load", SensorKind::Load, Some(52.0));
    // Those of the hub are there twice, as in the real service.
    let block = tenths(33.1 + 0.5 * wave(170.0, 30.0));
    add(ids::COOLANT.into(), "Coolant", SensorKind::Temperature, Some(tenths(coolant)));
    add(format!("{HUB}/coolant"), "Coolant", SensorKind::Temperature, Some(tenths(coolant)));
    add(format!("{BLOCK_SCREEN}/coolant"), "Coolant", SensorKind::Temperature, Some(block));
    for (probe, value) in [(1, 27.4), (2, 31.9)] {
        add(
            format!("{CASE}/probe{probe}"),
            &format!("Probe {probe}"),
            SensorKind::Temperature,
            Some(tenths(value + 0.3 * wave(90.0, 0.0))),
        );
    }
    let output = (412.0 + 20.0 * wave(61.0, 0.0)).round();
    let vrm = 46.0;
    if let Some(OptionValue::Choice(curve)) = config.devices.get(POWER).and_then(|d| d.options.get("psu.fanCurve"))
        && let Some(points) = nocue_core::option::psu_curve(curve)
        && let Some(target) = nocue_core::option::psu_curve_duty(&points, vrm)
    {
        add(format!("{POWER}/fan.curveDuty"), "Fan curve target", SensorKind::Load, Some(f64::from(target)));
    }
    let rail = 12.06 + 0.01 * wave(7.0, 0.0);
    for (id, name, kind, value) in [
        ("voltage.in", "Input voltage", SensorKind::Voltage, 230.0),
        ("current.in", "Input current", SensorKind::Current, output / 0.92 / 230.0),
        ("temperature.vrm", "VRM temperature", SensorKind::Temperature, vrm),
        ("temperature.case", "PSU case temperature", SensorKind::Temperature, 38.0),
        ("fan.rpm", "Fan speed", SensorKind::Speed, 0.0),
        ("fan.manual", "Manual fan control", SensorKind::Switch, 0.0),
        ("ocp.multi", "Multi-rail protection", SensorKind::Switch, 1.0),
        ("power.out", "Total output power", SensorKind::Power, output),
        ("power.rated", "Rated power", SensorKind::Power, 1000.0),
        ("load", "Output load", SensorKind::Load, output / 10.0),
        ("power.in.estimated", "Estimated input power", SensorKind::Power, output / 0.92),
        ("efficiency.estimated", "Estimated efficiency", SensorKind::Load, 92.0),
        ("12v.voltage", "+12 V voltage", SensorKind::Voltage, rail),
        ("12v.current", "+12 V current", SensorKind::Current, (output - 33.0) / rail),
        ("12v.power", "+12 V power", SensorKind::Power, output - 33.0),
        ("5v.voltage", "+5 V voltage", SensorKind::Voltage, 5.02),
        ("5v.current", "+5 V current", SensorKind::Current, 4.0),
        ("5v.power", "+5 V power", SensorKind::Power, 20.0),
        ("3v3.voltage", "+3.3 V voltage", SensorKind::Voltage, 3.31),
        ("3v3.current", "+3.3 V current", SensorKind::Current, 3.9),
        ("3v3.power", "+3.3 V power", SensorKind::Power, 13.0),
    ] {
        let value = if kind == SensorKind::Temperature || kind == SensorKind::Power { value.round() } else { value };
        add(format!("{POWER}/{id}"), name, kind, Some(value));
    }
    add(format!("{MOUSE}/battery"), "Battery", SensorKind::Battery, Some(if case == Case::Troubles { 9.0 } else { 78.0 }));
    add(format!("{HEADSET}/battery"), "Battery", SensorKind::Battery, (case != Case::Troubles).then_some(41.0));

    let status = match case {
        Case::TooHot | Case::PumpStopped | Case::PumpSilent => CoolingStatus::Critical,
        Case::Failsafe => CoolingStatus::Failsafe,
        _ => CoolingStatus::Normal,
    };
    let catalog = Catalog::new();
    let profile = catalog.resolve(&config.clone().with_group_rules().cooling);
    nocue_core::sensor::add_chip_max(&mut sensors, &mut values);
    let mut channels = Vec::new();
    // The hub calls its fans by their model, so they all have the same name.
    let pump = (HUB, 0, ChannelKind::Pump, "H150i".to_string());
    let fans = |device, count: u8| {
        (1..=count).map(move |i| (device, i, ChannelKind::Fan, if device == HUB { "QX RGB".into() } else { format!("Fan {i}") }))
    };
    for (i, (device, index, kind, name)) in std::iter::once(pump).chain(fans(HUB, 9)).chain(fans(CASE, 6)).enumerate() {
        let key = if device == HUB { link_key(index) } else { index.to_string() };
        let rule = profile.rule(device, &CoolingChannel { index, key: key.clone(), kind, name: String::new(), tells_duty: true });
        // What a sensor that is gone is replaced by.
        let sensor = if values.contains_key(&rule.sensor_id) { rule.sensor_id.as_str() } else { ids::COOLANT };
        // The other controller has nothing to do with a coolant that is too hot.
        let is_full = status != CoolingStatus::Normal && device == HUB;
        let (wanted, follows) = match rule.kind {
            _ if is_full => (100, None),
            RuleKind::Fixed => (rule.fixed_percent, None),
            RuleKind::Rpm => (super::rpm_duty(rule.target_rpm, 290.0, 17.0), None),
            RuleKind::Curve => (values.get(sensor).map_or(100, |t| catalog.evaluate(&rule.points, *t)), Some(sensor.to_string())),
        };
        let wanted = if kind == ChannelKind::Pump { wanted.max(MIN_PUMP_PERCENT) } else { wanted };
        let turning = &mut duty[i];
        *turning = if turning.is_nan() { wanted.into() } else { *turning + (f64::from(wanted) - *turning) * 0.35 };
        let rpm = match kind {
            ChannelKind::Pump if case == Case::PumpStopped => 0.0,
            ChannelKind::Pump => 780.0 + *turning * 31.0,
            ChannelKind::Fan if *turning < 1.0 || case == Case::Troubles && (device, index) == (CASE, 5) => 0.0,
            ChannelKind::Fan => 290.0 + *turning * 17.0 + (i as f64 * 37.0 % 23.0 - 11.0) * 2.0,
        };
        let rpm = (rpm / 10.0).round() * 10.0;
        let sensor = format!("{device}/{}.rpm", if index == 0 { "pump".into() } else { format!("fan{index}") });
        let is_silent = kind == ChannelKind::Pump && case == Case::PumpSilent;
        if !is_silent {
            values.insert(sensor.clone(), rpm);
        }
        sensors.push(SensorInfo::new(sensor, name.clone(), SensorKind::Speed));
        if device == HUB && kind == ChannelKind::Fan {
            let sensor = format!("{HUB}/{key}-temperature");
            values.insert(sensor.clone(), tenths(29.0 + f64::from(index) * 0.4 + 0.3 * wave(80.0, f64::from(index))));
            sensors.push(SensorInfo::new(sensor, format!("{name} temperature"), SensorKind::Temperature));
        }
        let duty = Some(turning.round() as u8);
        channels.push(ChannelState {
            device_id: device.into(),
            index,
            key,
            kind,
            name,
            rpm: (!is_silent).then_some(rpm as u16),
            duty,
            target: Some(wanted),
            follows,
        });
    }
    // Nothing comes from a cooler that noCUE is to leave alone.
    for device in [HUB, CASE].into_iter().filter(|device| control(config, device) != Some(true)) {
        let is_theirs = |id: &str| id.split_once('/').is_some_and(|(of, _)| of == device);
        channels.retain(|c| c.device_id != device);
        sensors.retain(|s| !is_theirs(&s.id));
        values.retain(|id, _| !is_theirs(id));
    }
    let mut state = SystemState {
        cooling: status,
        active_profile_id: profile.id,
        channels,
        sensors,
        values,
        devices: devices(case, config, status),
        alerts: alerts(case),
        strangers: vec![Stranger { kind: Some(DeviceKind::Accessory), name: "MM700 RGB".into() }],
        ..Default::default()
    };
    if matches!(case, Case::FirmwareMouse | Case::FirmwarePaused) {
        let target = nocue_core::firmware::FirmwareTarget { id: KATAR.into(), pid: 0x1BAC, version: "1.5.22".into() };
        if case == Case::FirmwareMouse {
            state.devices.push(DeviceState {
                id: target.id.clone(),
                kind: DeviceKind::Mouse,
                name: "KATAR PRO XT".into(),
                firmware: Some(target.version.clone()),
                zones: Zones::default().add("wheel", "Scroll wheel", LedShape::Dot, 1).0,
                ..super::service::device()
            });
            state.firmware.targets.push(target);
        } else {
            state.firmware.paused = Some(target);
        }
    }
    state
}

fn alerts(case: Case) -> Vec<Alert> {
    let hub = |code: &str, text: &str| vec![Alert { device_id: Some(HUB.into()), ..Alert::new(code, AlertLevel::Critical, text) }];
    match case {
        Case::TooHot => hub("coolant-critical", "Coolant is too hot. Check the pump and fans."),
        Case::PumpSilent => hub("pump-silent", SILENT),
        Case::PumpStopped => hub("pump-stopped", "The pump may have stopped. Shut the PC down and check it."),
        Case::Failsafe => hub("cooling-failsafe", "No coolant reading. Check the cooler's USB connection."),
        Case::Troubles => vec![Alert::new(
            "sensor-fallback",
            AlertLevel::Warning,
            "The GPU temperature is missing, so the fans that follow it follow the coolant instead.",
        )],
        _ => Vec::new(),
    }
}

/// Zones that share one frame, one after the other.
#[derive(Default)]
struct Zones(Vec<LedZone>);

impl Zones {
    fn add(mut self, id: &str, name: &str, shape: LedShape, count: usize) -> Self {
        let offset = self.0.last().map_or(0, |z| z.offset + z.count);
        self.0.push(LedZone { id: id.into(), name: name.into(), shape, offset, count, places: Vec::new() });
        self
    }

    fn many(self, how_many: usize, id: &str, name: &str, shape: LedShape, count: usize) -> Self {
        (1..=how_many).fold(self, |zones, i| zones.add(&format!("{id}{i}"), &format!("{name} {i}"), shape, count))
    }
}

fn devices(case: Case, config: &NoCueConfig, status: CoolingStatus) -> Vec<DeviceState> {
    use LedShape::{Dot, Ring, Strip};
    // A fan of the hub and the lights in it have the same key.
    let hub = Zones::default().add(&link_key(0), "H150i", Ring, 20);
    let hub = (1..=9).fold(hub, |zones, i| zones.add(&link_key(i), "QX RGB", Ring, 34)).add("chain-10", "XD5 RGB ELITE", Ring, 22);
    let case_port = config.devices.get(CASE).and_then(|d| d.options.get("case.port"));
    let panel = |zones: Zones, port| {
        if case_port == Some(&choice(port)) {
            zones.add("case.logo", "1000D logo", Dot, 4).add("case.panel", "1000D front panel", Strip, 18)
        } else {
            zones
        }
    };
    let case_lights = panel(Zones::default(), "port1").many(3, "port1.", "Port 1, LL RGB fan", Ring, 16);
    let case_lights = panel(case_lights, "port2").many(2, "port2.", "Port 2, RGB LED strip", Strip, 10);
    let node =
        Zones::default().many(4, "port1.", "Port 1, RGB LED strip", Strip, 10).many(2, "port2.", "Port 2, LS100 strip (450 mm)", Strip, 27);
    let mouse = Zones::default().add("logo", "Logo", Dot, 1).add("wheel", "Scroll wheel", Dot, 1);
    let mouse = mouse.add("dpi", "DPI light", Dot, 3).add("side", "Side button", Dot, 1).many(4, "bar", "Light bar", Dot, 1);
    let headset =
        Zones::default().add("logo", "Logo", Dot, 1).add("microphone", "Microphone", Dot, 1).add("battery", "Battery light", Dot, 1);
    let keys = keyboard();
    let keyboard = LedZone { id: "keys".into(), name: "Keys".into(), shape: LedShape::Field, offset: 0, count: keys.len(), places: keys };

    let device = |kind, id: &str, name: &str, firmware: &str, zones: Vec<LedZone>, options: Vec<DeviceOption>| {
        let chosen = config.devices.get(id).map(|own| &own.options);
        let now = |mut option: DeviceOption| {
            if let Some(value) = chosen.and_then(|own| own.get(&option.id)).filter(|value| option.kind.fits(value)) {
                option.value.clone_from(value);
            }
            option
        };
        DeviceState {
            kind,
            id: id.into(),
            name: name.into(),
            firmware: (!firmware.is_empty()).then(|| firmware.into()),
            is_tested: false,
            zones,
            options: options.into_iter().map(now).collect(),
            ..super::service::device()
        }
    };
    let mut all = vec![
        DeviceState { cooling: Some(status), ..device(DeviceKind::Cooler, HUB, "iCUE LINK System Hub", "2.4.1", hub.0, vec![]) },
        DeviceState {
            cooling: Some(CoolingStatus::Normal),
            ..device(
                DeviceKind::Cooler,
                CASE,
                "OBSIDIAN 1000D",
                "0.9.212",
                case_lights.0,
                [vec![case_option()], port(1, "ll", 3), port(2, "strip", 2), fans()].concat(),
            )
        },
        device(DeviceKind::Lights, NODE, "Lighting Node PRO", "0.10.4", node.0, [port(1, "strip", 4), port(2, "ls100", 2)].concat()),
        DeviceState {
            is_tested: true,
            ..device(
                DeviceKind::Lights,
                MEMORY,
                "Vengeance RGB PRO DDR4",
                "",
                Zones::default().many(4, "dimm", "DIMM", Strip, 10).0,
                vec![],
            )
        },
        DeviceState {
            is_tested: true,
            parent: Some(HUB.into()),
            ..device(DeviceKind::Screen, HUB_SCREEN, "iCUE LINK LCD", "1.3.0", vec![], vec![])
        },
        // Its lights, its screen and its thermometer each have a driver, and all three report it.
        device(
            DeviceKind::Lights,
            BLOCK_SCREEN,
            "XC7 RGB Elite LCD",
            "1.0.8",
            Zones::default().add("block", "Water block", Ring, 31).0,
            vec![],
        ),
        device(DeviceKind::Screen, BLOCK_SCREEN, "XC7 RGB Elite LCD", "1.0.8", vec![], vec![]),
        device(DeviceKind::Accessory, BLOCK_SCREEN, "XC7 RGB Elite LCD", "1.0.8", vec![], vec![]),
        DeviceState {
            keys: [("mute", "Mute", nocue_core::key::Press::Mute), ("play", "Play or pause", nocue_core::key::Press::PlayPause)]
                .into_iter()
                .map(|(id, name, usual)| nocue_core::key::KeyInfo {
                    id: id.into(),
                    name: name.into(),
                    usual: Some(usual),
                    is_dial: false,
                    place: None,
                })
                .collect(),
            ..device(DeviceKind::Keyboard, KEYBOARD, "K70 RGB PRO", "1.13.67", vec![keyboard], keyboard_options())
        },
        device(DeviceKind::Mouse, MOUSE, "Dark Core RGB PRO", "4.7.23", mouse.0, mouse_options()),
        device(DeviceKind::Headset, HEADSET, "Virtuoso RGB Wireless XT", "5.12.112", headset.0, headset_options()),
        device(
            DeviceKind::PowerSupply,
            POWER,
            "HX1000i",
            "",
            vec![],
            vec![option("psu.fanCurve", "Power supply fan", "Fan curve preview (°C:duty %)", OptionKind::Text { max: 80 }, choice(""))],
        ),
    ];
    if case == Case::NewCooler {
        all.push(device(DeviceKind::Cooler, NEW, "H100i RGB PRO XT", "", vec![], vec![]));
    }
    for cooler in all.iter_mut().filter(|d| d.kind == DeviceKind::Cooler) {
        match control(config, &cooler.id) {
            Some(true) => {}
            answer => (cooler.needs_consent, cooler.cooling) = (answer.is_none(), None),
        }
    }
    if case == Case::Troubles {
        for device in all.iter_mut().filter(|d| d.id == HEADSET) {
            device.connected = false;
            device.problem = Some("It's switched off or out of reach. Turn it on, and check that its receiver is plugged in.".into());
            device.zones.clear();
        }
    }
    all
}

fn choices(all: &[(&str, &str)]) -> OptionKind {
    OptionKind::Choice(all.iter().map(|(id, name)| Choice { id: (*id).into(), name: (*name).into() }).collect())
}

fn number(min: i32, max: i32, step: i32, unit: &str) -> OptionKind {
    OptionKind::Number { min, max, step, unit: unit.into() }
}

fn option(id: impl Into<String>, group: impl Into<String>, name: &str, kind: OptionKind, usual: OptionValue) -> DeviceOption {
    DeviceOption {
        id: id.into(),
        name: name.into(),
        group: group.into(),
        kind,
        value: usual.clone(),
        usual,
        reopens: false,
        is_kept: false,
    }
}

fn choice(id: &str) -> OptionValue {
    OptionValue::Choice(id.into())
}

/// What hangs on a port for lights. The controller can't find that out by itself.
fn port(port: u8, holds: &str, count: i32) -> Vec<DeviceOption> {
    let group = format!("RGB port {port}");
    let what = [
        ("none", "Nothing connected"),
        ("hd", "HD RGB fan"),
        ("ll", "LL RGB fan"),
        ("ml", "ML PRO RGB fan"),
        ("ql", "QL RGB fan"),
        ("strip", "RGB LED strip"),
        ("ls100", "LS100 strip (450 mm)"),
        ("xd5", "XD5 pump and reservoir"),
    ];
    let kind = option(format!("port{port}.kind"), &group, "Connected device", choices(&what), choice("none"));
    let number = option(format!("port{port}.count"), &group, "Number connected", number(0, 6, 1, ""), OptionValue::Number(0));
    let set = |option, value| DeviceOption { value, reopens: true, ..option };
    vec![set(kind, choice(holds)), set(number, OptionValue::Number(count))]
}

fn fans() -> Vec<DeviceOption> {
    let kinds = [("unknown", "Not sure (at least 50%)"), ("fan", "Fan"), ("pump", "Pump")];
    let goodbye = option("goodbye", "Cooling", "Fan speed without noCUE", number(60, 100, 1, "%"), OptionValue::Number(100));
    let port = |fan| option(format!("fan{fan}.kind"), format!("Fan port {fan}"), "What hangs here", choices(&kinds), choice("unknown"));
    std::iter::once(goodbye).chain((1..=6).map(|fan| DeviceOption { reopens: true, ..port(fan) })).collect()
}

fn keyboard_options() -> Vec<DeviceOption> {
    let rates = [("1000", "1,000 Hz"), ("2000", "2,000 Hz"), ("4000", "4,000 Hz"), ("8000", "8,000 Hz")];
    vec![
        option("rate", "Keys", "How often it reports to the PC", choices(&rates), choice("1000")),
        option("lock", "Keys", "Ignore the Windows key", OptionKind::Switch, OptionValue::Switch(false)),
        option("lock.color", "Keys", "Colour of the lock light", OptionKind::Color, OptionValue::Color(Rgb::WHITE)),
    ]
}

fn mouse_options() -> Vec<DeviceOption> {
    // The mouse remembers these by itself.
    let dpi = |stage, name, dpi| DeviceOption {
        is_kept: true,
        ..option(format!("dpi{stage}"), "Sensitivity", name, number(100, 18_000, 50, "DPI"), OptionValue::Number(dpi))
    };
    let sleep = [("5", "5 minutes"), ("15", "15 minutes"), ("30", "30 minutes"), ("never", "Never")];
    vec![
        dpi(1, "Stage 1", 800),
        dpi(2, "Stage 2", 1600),
        dpi(3, "Stage 3", 3200),
        option("dpi1.color", "Sensitivity", "Colour for stage 1", OptionKind::Color, OptionValue::Color(Rgb::new(0xFF, 0x20, 0x10))),
        option("snap", "Movement", "Straighten lines", OptionKind::Switch, OptionValue::Switch(false)),
        option("lift", "Movement", "Stops tracking when lifted", choices(&[("low", "Early"), ("high", "Late")]), choice("low")),
        option("sleep", "Battery", "Goes to sleep after", choices(&sleep), choice("15")),
    ]
}

fn headset_options() -> Vec<DeviceOption> {
    let sleep = [("10", "10 minutes"), ("30", "30 minutes"), ("60", "1 hour"), ("never", "Never")];
    vec![
        option("sidetone", "Sound", "Hear your own voice", number(0, 100, 1, "%"), OptionValue::Number(0)),
        option("mute.color", "Lights", "Microphone light while muted", OptionKind::Color, OptionValue::Color(Rgb::new(0xFF, 0, 0))),
        option("sleep", "Battery", "Goes to sleep after", choices(&sleep), choice("30")),
    ]
}

fn case_option() -> DeviceOption {
    let ports = [("none", "Not connected"), ("port1", "RGB port 1 (factory wiring)"), ("port2", "RGB port 2")];
    DeviceOption { reopens: true, ..option("case.port", "Case lighting", "1000D logo and front panel", choices(&ports), choice("none")) }
}

/// An American keyboard with 108 keys, in hundredths of a key.
fn keyboard() -> Vec<Place> {
    let mut keys = Vec::new();
    // Each row: how far down, and then the keys by their width. Negative ones are gaps.
    let rows: [(u16, &[i32]); 6] = [
        (
            0,
            &[100, -100, 100, 100, 100, 100, -50, 100, 100, 100, 100, -50, 100, 100, 100, 100, -25, 100, 100, 100, -25, 100, 100, 100, 100],
        ),
        (150, &[100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 200, -25, 100, 100, 100, -25, 100, 100, 100, 100]),
        (250, &[150, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 150, -25, 100, 100, 100, -25, 100, 100, 100]),
        (350, &[175, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 225, -350, 100, 100, 100]),
        (450, &[225, 100, 100, 100, 100, 100, 100, 100, 100, 100, 100, 275, -125, 100, -125, 100, 100, 100]),
        (550, &[125, 125, 125, 625, 125, 125, 125, 125, -25, 100, 100, 100, -25, 200, 100]),
    ];
    for (y, row) in rows {
        let mut x = 0u16;
        for width in row {
            let size = width.unsigned_abs() as u16;
            if *width > 0 {
                keys.push(Place { x, y, width: size, height: 100 });
            }
            x += size;
        }
    }
    // The tall ones of the number pad.
    keys.extend([250, 450].map(|y| Place { x: 2150, y, width: 100, height: 200 }));
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_what_it_says() {
        let state = measure(0.0, Case::Normal, &config(), &mut [f64::NAN; FANS + 1]);
        assert_eq!((state.channels.len(), state.devices.len()), (FANS + 1, 12));
        assert_eq!(state.devices.iter().map(|d| d.zones.len()).sum::<usize>(), 41);
        let case = state.devices.iter().find(|d| d.id == CASE).unwrap();
        let front: Vec<_> = case.zones.iter().filter(|z| z.id.starts_with("case.")).map(|z| (z.id.as_str(), z.count)).collect();
        assert_eq!(front, [("case.logo", 4), ("case.panel", 18)]);
        for device in &state.devices {
            let mut next = 0;
            for zone in &device.zones {
                assert_eq!(zone.offset, next, "{} {}", device.name, zone.name);
                assert!(zone.places.len() == if zone.shape == LedShape::Field { zone.count } else { 0 });
                next += zone.count;
            }
            for option in &device.options {
                assert!(option.kind.fits(&option.value) && option.kind.fits(&option.usual), "{} {}", device.name, option.name);
            }
        }
    }

    #[test]
    fn no_two_keys_share_a_place() {
        let keys = keyboard();
        assert_eq!(keys.len(), 108);
        for (i, a) in keys.iter().enumerate() {
            assert!(a.x + a.width <= 2250 && a.y + a.height <= 650, "{a:?}");
            for b in &keys[..i] {
                assert!(a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y, "{a:?} {b:?}");
            }
        }
    }
}
