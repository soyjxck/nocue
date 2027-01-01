// SPDX-License-Identifier: GPL-3.0-or-later
//! PCs that are put together differently: how many fans there are, what they hang on, and where the user has said they are.

use nocue_core::{
    config::{ChannelRule, FanGroup, LightingConfig, NoCueConfig, RuleKind, channel_key},
    cooling::ProfileCatalog,
    device::{ChannelKind, CoolingChannel, LedShape, LedZone, MIN_PUMP_PERCENT},
    sensor::{SensorInfo, SensorKind, Values, ids},
    state::{ChannelState, CoolingStatus, DeviceKind, DeviceState, SystemState},
};
use nocue_engine::Catalog;

use super::service::{device, zone};

#[derive(Debug, PartialEq, Eq)]
pub struct Build {
    /// Of its pictures.
    pub name: &'static str,
    /// What is called a cooler or a hub, how many pumps it has and how many fans.
    pub cooler: Option<(&'static str, u8, u8)>,
    /// Fans on a controller without a pump.
    pub others: u8,
    /// Of the memory.
    pub modules: usize,
    pub strips: usize,
    /// By the numbers of their fans, from 101 on for those of the other controller. True for a radiator.
    pub groups: &'static [(&'static str, bool, &'static [u8])],
}

const COOLER: &str = "cooler:DEMO";
const OTHER: &str = "commander-pro:DEMO";
/// From here on the fans are on the other controller.
const SECOND: u8 = 100;

pub const BUILDS: &[Build] = &[
    Build { name: "pc-240", cooler: Some(("H100i RGB PRO XT", 1, 2)), others: 0, modules: 2, strips: 0, groups: &[] },
    Build { name: "pc-280", cooler: Some(("H115i RGB PLATINUM", 1, 2)), others: 0, modules: 4, strips: 0, groups: &[] },
    Build { name: "pc-360", cooler: Some(("TITAN 360 RX", 1, 3)), others: 0, modules: 2, strips: 0, groups: &[] },
    Build { name: "pc-420", cooler: Some(("NAUTILUS 420 RS", 1, 3)), others: 0, modules: 1, strips: 0, groups: &[] },
    Build {
        name: "pc-push-pull",
        cooler: Some(("H150i ELITE", 1, 6)),
        others: 0,
        modules: 2,
        strips: 0,
        groups: &[("Radiator", true, &[1, 2, 3, 4, 5, 6])],
    },
    Build {
        name: "pc-full-tower",
        cooler: Some(("H170i ELITE", 1, 10)),
        others: 0,
        modules: 4,
        strips: 0,
        groups: &[("Radiator", true, &[1, 2, 3]), ("Front", false, &[4, 5, 6]), ("Bottom", false, &[7, 8, 9]), ("Back", false, &[10])],
    },
    Build { name: "pc-exhaust", cooler: None, others: 1, modules: 2, strips: 0, groups: &[] },
    Build {
        name: "pc-loop",
        cooler: Some(("iCUE LINK System Hub", 1, 7)),
        others: 0,
        modules: 2,
        strips: 0,
        groups: &[("Top radiator", true, &[1, 2, 3]), ("Side radiator", true, &[4, 5, 6]), ("Back", false, &[7])],
    },
    Build {
        name: "pc-fans-only",
        cooler: None,
        others: 6,
        modules: 2,
        strips: 0,
        groups: &[("Front", false, &[101, 102, 103]), ("Top", false, &[104, 105]), ("Back", false, &[106])],
    },
    Build {
        name: "pc-mixed",
        cooler: Some(("H100i ELITE", 1, 2)),
        others: 4,
        modules: 8,
        strips: 0,
        groups: &[("Radiator", true, &[1, 2]), ("Front", false, &[101, 102, 103])],
    },
    Build { name: "pc-two-pumps", cooler: Some(("iCUE LINK System Hub", 2, 3)), others: 0, modules: 2, strips: 0, groups: &[] },
    Build { name: "pc-pump-only", cooler: Some(("XD5 RGB ELITE", 1, 0)), others: 3, modules: 2, strips: 0, groups: &[] },
    Build { name: "pc-strips", cooler: Some(("H100i ELITE", 1, 2)), others: 0, modules: 2, strips: 4, groups: &[] },
    Build { name: "pc-unclear", cooler: Some(("H150i ELITE", 1, 9)), others: 0, modules: 2, strips: 0, groups: &[] },
];

pub fn config(build: &Build) -> NoCueConfig {
    let fan = |number: &u8| {
        let device = if *number > SECOND { OTHER } else { COOLER };
        channel_key(device, &(number % SECOND).to_string())
    };
    let group = |(i, (name, is_radiator, fans)): (usize, &(&str, bool, &[u8]))| FanGroup {
        id: format!("group-{}", i + 1),
        name: (*name).into(),
        radiator_of: is_radiator.then(|| COOLER.into()),
        fans: fans.iter().map(fan).collect(),
    };
    NoCueConfig {
        groups: build.groups.iter().enumerate().map(group).collect(),
        lighting: LightingConfig { brightness: 80, ..super::data::config().lighting },
        ..NoCueConfig::default()
    }
}

pub fn measure(seconds: f64, build: &Build, config: &NoCueConfig) -> SystemState {
    let wave = |period: f64, shift: f64| ((seconds + shift) * std::f64::consts::TAU / period).sin();
    let coolant = ((32.6 + 0.4 * wave(120.0, 0.0)) * 10.0).round() / 10.0;
    let mut values: Values = [
        (ids::CPU_TEMPERATURE, (51.0 + 2.0 * wave(23.0, 0.0)).round()),
        (ids::CPU_LOAD, (14.0 + 6.0 * wave(23.0, 0.0)).round()),
        (ids::GPU_TEMPERATURE, (41.0 + wave(90.0, 0.0)).round()),
        (ids::GPU_LOAD, (7.0 + 4.0 * wave(31.0, 0.0)).round()),
    ]
    .map(|(id, value)| (id.to_string(), value))
    .into();
    let mut sensors = vec![
        SensorInfo::new(ids::CPU_TEMPERATURE, "CPU package", SensorKind::Temperature),
        SensorInfo::new(ids::CPU_LOAD, "CPU load", SensorKind::Load),
        SensorInfo::new(ids::GPU_TEMPERATURE, "GPU temperature", SensorKind::Temperature),
        SensorInfo::new(ids::GPU_LOAD, "GPU load", SensorKind::Load),
    ];
    if build.cooler.is_some() {
        values.insert(ids::COOLANT.into(), coolant);
        sensors.push(SensorInfo::new(ids::COOLANT, "Coolant", SensorKind::Temperature));
    }
    let catalog = Catalog::new();
    let config = config.clone().with_group_rules();
    let profile = catalog.resolve(&config.cooling);
    nocue_core::sensor::add_chip_max(&mut sensors, &mut values);
    let mut channels = Vec::new();
    let mut add = |device: &str, index: u8, kind: ChannelKind| {
        let is_pump = kind == ChannelKind::Pump;
        let (key, name) = if is_pump { (format!("pump{index}"), "Pump".to_string()) } else { (index.to_string(), format!("Fan {index}")) };
        let channel = CoolingChannel { index, key: key.clone(), kind, name: name.clone(), tells_duty: true };
        let rule: &ChannelRule = profile.rule(device, &channel);
        let duty = match rule.kind {
            RuleKind::Fixed => rule.fixed_percent,
            RuleKind::Rpm => super::rpm_duty(rule.target_rpm, 310.0, 17.4),
            RuleKind::Curve => values.get(&rule.sensor_id).map_or(40, |t| catalog.evaluate(&rule.points, *t)),
        };
        let duty = if is_pump { duty.max(MIN_PUMP_PERCENT) } else { duty };
        let rpm = if is_pump {
            780.0 + f64::from(duty) * 20.6
        } else {
            310.0 + f64::from(duty) * 17.4 + f64::from(u16::from(index) * 37 % 23) * 2.0
        };
        let rpm = (((rpm + 5.0 * wave(7.0, f64::from(index))) / 10.0).round() * 10.0) as u16;
        let (duty, follows) = (Some(duty), None);
        channels.push(ChannelState { device_id: device.into(), index, key, kind, name, rpm: Some(rpm), duty, target: duty, follows });
    };
    if let Some((_, pumps, fans)) = build.cooler {
        (0..pumps).for_each(|i| add(COOLER, i, ChannelKind::Pump));
        (1..=fans).for_each(|i| add(COOLER, i, ChannelKind::Fan));
    }
    (1..=build.others).for_each(|i| add(OTHER, i, ChannelKind::Fan));
    SystemState {
        cooling: if channels.is_empty() { CoolingStatus::Disconnected } else { CoolingStatus::Normal },
        devices: devices(build, &channels),
        channels,
        sensors,
        values,
        active_profile_id: profile.id,
        ..Default::default()
    }
}

fn devices(build: &Build, channels: &[ChannelState]) -> Vec<DeviceState> {
    // Each pump and each fan has a ring of lights.
    let rings = |device: &str| {
        let mut offset = 0;
        let mut zones: Vec<LedZone> = Vec::new();
        for channel in channels.iter().filter(|c| c.device_id == device) {
            let count = if channel.kind == ChannelKind::Pump { 24 } else { 8 };
            zones.push(zone(&channel.key, &channel.name, LedShape::Ring, offset, count));
            offset += count;
        }
        zones
    };
    let strips = |what: &str, count: usize, leds: usize| -> Vec<LedZone> {
        (0..count).map(|i| zone(&format!("{what}{i}"), &format!("{what} {}", i + 1), LedShape::Strip, i * leds, leds)).collect()
    };
    let found = |kind, id: &str, name: &str, zones| DeviceState {
        kind,
        id: id.into(),
        name: name.into(),
        connected: true,
        cooling: (kind == DeviceKind::Cooler).then_some(CoolingStatus::Normal),
        zones,
        ..device()
    };
    let mut all = Vec::new();
    if let Some((name, ..)) = build.cooler {
        all.push(found(DeviceKind::Cooler, COOLER, name, rings(COOLER)));
    }
    if build.others > 0 {
        all.push(found(DeviceKind::Cooler, OTHER, "Commander PRO", rings(OTHER)));
    }
    if build.modules > 0 {
        all.push(found(DeviceKind::Lights, "memory:DEMO", "Vengeance RGB", strips("DIMM", build.modules, 10)));
    }
    if build.strips > 0 {
        all.push(found(DeviceKind::Lights, "node:DEMO", "Lighting Node CORE", strips("Strip", build.strips, 12)));
    }
    all
}
