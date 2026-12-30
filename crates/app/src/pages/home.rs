// SPDX-License-Identifier: GPL-3.0-or-later
//! Is everything all right?

use nocue_core::{
    config::CoolingConfig,
    device::{ChannelKind, LedShape},
    sensor::{SensorKind, ids},
    state::{ChannelState, CoolingStatus, DeviceKind, DeviceState, SystemState},
};
use nocue_window::{Chip, Choice, HomeData, MainWindow, MessageCard, Page, SceneRow, StageData, Temperature};
use slint::ComponentHandle;

use crate::{
    app::{App, Core},
    logic::{
        advice::{self, Fix},
        devices,
        groups::{self, Cluster},
        hardware,
        names::{self, Names},
        profiles,
        session::{Link, Pace, Session, Whose},
        speeds, units,
    },
    pages::{
        devices::{battery, is_nearly_empty, look, looks},
        radiator::RadiatorQuestion,
        scenery::{self, GroupWords, Item, PartWords, Room, Scenery, Shape},
        scenes::show_list,
        trace::{Line, down, draw_line},
    },
    preview::Stills,
    rows::{Rows, choice},
    shell::{card, mood},
    stage::Kind,
};

/// The usual ends of a scale for coolant and for chips, in Celsius. The lines are drawn on them, so a quiet hour looks quiet.
pub const COOLANT_SCALE: (f32, f32) = (20.0, 60.0);
pub const CHIP_SCALE: (f32, f32) = (30.0, 100.0);
/// How far the scale goes on past the limit, so that the limit is always on it.
const PAST_LIMIT: f32 = 8.0;
/// More memory than this is no picture any more.
const MOST_MODULES: usize = 8;
const MOST_CHIPS: usize = 6;
/// Of devices on the stage of a PC without a cooler.
const MOST_OTHERS: usize = 8;

#[derive(Default)]
pub struct HomePage {
    /// What the two buttons on the messages do, from the headline down.
    fixes: Vec<(Fix, Fix)>,
    /// Whose coolant is on show, if there are several.
    cooler: Option<String>,
    pub scenery: Scenery,
    pub radiator: RadiatorQuestion,
    others: Rows<MessageCard>,
    temperatures: Rows<Temperature>,
    profiles: Rows<Choice>,
    chips: Rows<Chip>,
    scenes: (Rows<SceneRow>, Rows<Choice>),
}

impl HomePage {
    pub fn show(&mut self, core: &Core, stills: &mut Stills, window: &MainWindow) {
        let data = window.global::<HomeData>();
        let session = &core.session;
        let (state, cooling, names) = (session.state(), session.cooling(), session.names());

        let (headline, others) = advice::on_home(session.situation());
        self.fixes = std::iter::once(&headline).chain(&others).map(|m| (m.fix.clone(), m.or.clone())).collect();
        data.set_status(card(&headline));
        data.set_others(self.others.show(others.iter().map(card)));

        // A short gap keeps the readings, with dashes. When nothing can come for a while, they only get in the way.
        let is_hopeless =
            matches!(session.link(), Link::Unreachable | Link::WrongVersion) || state.is_some_and(|s| s.cooling == CoolingStatus::Blocked);
        if let Some(warmest) = state.and_then(|s| hardware::warmest(s, self.cooler.as_deref())) {
            self.cooler = Some(warmest.into());
        }
        let coolant = self.cooler.as_deref().map_or(ids::COOLANT.into(), hardware::coolant_id);
        // There may be more than one. The warmest is the one closest to its limit, and then it says whose it is.
        let is_one_of_several = session.hardware().is_some_and(|h| hardware::with_coolant(h).count() > 1);
        let whose = self.cooler.as_deref().filter(|_| is_one_of_several).map(|id| names.device(id));
        // Without a cooler there is no coolant, and nothing to choose a profile for.
        let has_cooler = session.hardware().is_none_or(hardware::has_cooler);
        let tiles = [(coolant.as_str(), "Coolant"), (ids::CPU_TEMPERATURE, "CPU"), (ids::GPU_TEMPERATURE, "GPU")];
        let tiles = tiles.into_iter().skip(usize::from(!has_cooler)).filter(|_| !is_hopeless);
        data.set_temperatures(self.temperatures.show(tiles.map(|(id, name)| temperature(id, name, whose.as_deref(), session))));

        let list = cooling.filter(|_| has_cooler).into_iter().flat_map(|c| profiles::all(&*core.parts.profiles, c));
        let active = profiles::shown(&*core.parts.profiles, session).map(|p| p.id).unwrap_or_default();
        data.set_profile_of(session.profile_scene().map(|scene| scene.name.as_str()).unwrap_or_default().into());
        show_list(core, &mut self.scenes, window);
        data.set_profiles(self.profiles.choices(list.map(|p| choice(p.id.as_str(), p.name.as_str(), profiles::describe(p))), &active));

        // Never before something that is more important.
        let is_calm = matches!(headline.mood, advice::Mood::Good) && others.is_empty();
        self.radiator.show(core, stills, window, is_calm);
        self.show_stage(core, stills, window);
        data.set_chips(self.chips.show(chips(session)));
    }

    /// The coolers of this PC with everything on them, and its memory as well if there is only one cooler.
    fn show_stage(&mut self, core: &Core, stills: &mut Stills, window: &MainWindow) {
        let data = window.global::<StageData>();
        let session = &core.session;
        let nothing = SystemState::default();
        let hardware = session.hardware().unwrap_or(&nothing);
        let (state, names) = (session.state(), session.names());
        let clusters = groups::clusters(hardware, session.groups(), names);
        let single_controller = hardware::only_controller(hardware).is_some();
        let modules = |d: &&DeviceState| d.kind == DeviceKind::Lights && d.connected && d.zones.iter().all(|z| z.shape == LedShape::Strip);
        let memory: Vec<&DeviceState> = hardware
            .devices
            .iter()
            .filter(modules)
            .filter(|d| single_controller && !d.zones.is_empty() && d.zones.len() <= MOST_MODULES)
            .collect();
        // Without a cooler the other devices are what there is to see.
        let others: Vec<&DeviceState> = hardware.devices.iter().filter(|_| !hardware::has_cooler(hardware)).take(MOST_OTHERS).collect();

        let (mut shapes, mut leds, mut groups, mut parts, mut owners) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for cluster in &clusters {
            let channels: Vec<&ChannelState> = cluster.channels().collect();
            let (items, lit) = scenery::channels(core, hardware, &channels);
            shapes.push(Shape { items, radiators: scenery::radiators(cluster) });
            leds.extend(lit);
            groups.push(cluster_words(cluster, names, clusters.len() > 1));
            owners.extend(channels.iter().map(|c| c.device_id.as_str()));
            parts.extend(channels.iter().map(|channel| {
                // What was measured is only shown while it is fresh.
                let now = state.and_then(|s| s.channels.iter().find(|c| c.device_id == channel.device_id && c.key == channel.key));
                part_words(channel, now, names.channel(&channel.device_id, &channel.key))
            }));
        }
        for device in memory {
            let frame = scenery::still_light(core, device);
            shapes.push(Shape::loose(device.zones.iter().map(|zone| Item::lit(Kind::Strip, zone)).collect()));
            leds.extend(device.zones.iter().map(|z| frame.get(z.offset..z.offset + z.count).unwrap_or_default().to_vec()));
            parts.extend(device.zones.iter().map(|_| PartWords::default()));
            let spoken = format!("{}. Opens its lights", names.device(&device.id));
            groups.push(GroupWords { key: device.id.clone(), spoken, ..Default::default() });
        }
        for device in others {
            let looks = looks(core, hardware, device);
            if !looks.shape.items.is_empty() {
                shapes.push(looks.shape);
                leds.extend(looks.leds);
                parts.extend(looks.words);
                let name = names.device(&device.id);
                groups.push(GroupWords { key: device.id.clone(), spoken: format!("{name}. Opens its lights"), name, ..Default::default() });
            }
        }
        let room = if groups.iter().all(|g| g.name.is_empty()) && clusters.is_empty() { Room::Stage } else { Room::StageWithWords };
        self.scenery.set(shapes, room, window.window().scale_factor());
        self.scenery.show(&data, groups, parts);
        let screens = self.scenery.screens(core, hardware, &owners);
        self.scenery.draw(&data, &leds, &stills.draw(core, &screens));
    }

    /// Another page is on show.
    pub fn rest(&mut self) {
        self.scenery.rest();
        self.radiator = RadiatorQuestion::default();
    }

    /// What a button does. 0 is the headline, and `is_other` the second button of a question.
    pub fn fix(&self, index: usize, is_other: bool) -> Fix {
        let (fix, other) = self.fixes.get(index).cloned().unwrap_or_default();
        if is_other { other } else { fix }
    }
}

impl App {
    pub fn choose_profile(&mut self, id: &str) {
        let (now, session) = (self.core.now(), &mut self.core.session);
        if profiles::shown(&*self.core.parts.profiles, session).is_some_and(|shown| shown.id == id) {
            return;
        }
        match session.profile_scene().map(|scene| scene.id.clone()) {
            Some(scene) => session.change_scene(&scene, Pace::Click, now, |scene| scene.profile_id = Some(id.into())),
            None => session.change_cooling(Pace::Click, now, |c| c.active_profile_id = id.into()),
        }
    }

    /// From the icon by the clock, where nobody can see which scene a page is changing.
    pub fn choose_profile_now(&mut self, id: &str) {
        let whose = self.core.session.whose().clone();
        self.core.session.set_whose(Whose::Now);
        self.choose_profile(id);
        self.core.session.set_whose(whose);
    }

    /// Something on the stage was clicked: fans and pumps lead to their speeds, and lights lead to their effect.
    pub fn open_group(&mut self, key: &str) {
        let controllers = self.core.session.hardware().map(hardware::controllers).unwrap_or_default();
        let (is_controller, is_only_one) = (controllers.iter().any(|c| c.id == key), controllers.len() == 1);
        let is_group = key.starts_with(speeds::GROUP) || key == speeds::FANS;
        if !is_controller && !is_group {
            self.go_to(Page::Lighting);
            self.lighting(|page, _| page.choose_device(key));
            return;
        }
        self.go_to(Page::Cooling);
        if is_group {
            self.cooling(|page, cx| page.choose_part(cx, key));
        } else if !is_only_one {
            self.cooling(|page, cx| page.choose_controller(cx.core, key));
        } else {
            self.cooling(|page, cx| page.choose_part(cx, speeds::FANS));
        }
    }
}

/// `whose` is the cooler that the coolant is in, if there are several.
fn temperature(id: &str, name: &str, whose: Option<&str>, session: &Session) -> Temperature {
    let (state, fahrenheit) = (session.state(), session.fahrenheit());
    let read = |id: &str| state.and_then(|s: &SystemState| s.values.get(id).copied());
    let busy = |load: Option<f64>| load.map(|l| format!("{}% busy", units::number(l, 0)));
    let celsius = read(id);
    let is_coolant = hardware::is_coolant(id);
    let limit = session.cooling().map_or(CoolingConfig::default().critical_coolant, |c| c.critical_coolant);
    let detail = match (celsius, state) {
        (None, None) => String::new(),
        (None, Some(_)) => "No reading".into(),
        (Some(_), _) if is_coolant => format!("Limit {}", units::temperature(limit, fahrenheit, 0)),
        (Some(_), _) if id == ids::CPU_TEMPERATURE => busy(read(ids::CPU_LOAD)).unwrap_or_default(),
        _ => {
            let power = read(ids::GPU_POWER).map(|w| format!("{} W", units::number(w, 0)));
            [busy(read(ids::GPU_LOAD)), power].into_iter().flatten().collect::<Vec<_>>().join(", ")
        }
    };
    let value = celsius.map_or("–".into(), |c| units::number(units::from_celsius(c, fahrenheit), units::decimals(id)));
    let unit = celsius.map_or("", |_| units::symbol(fahrenheit));
    let spare = match celsius {
        Some(now) if is_coolant => advice::spare(now, limit, fahrenheit),
        _ => detail.clone(),
    };
    let name = whose.filter(|_| is_coolant).map_or_else(|| name.to_string(), |whose| format!("{name}, {whose}"));
    let spoken = match (celsius.is_some(), is_coolant) {
        (false, _) => format!("{name}: no reading"),
        (_, true) => format!("{name}: {value} {unit}. {spare}. {detail}"),
        (_, false) => format!("{name}: {value} {unit}. {detail}"),
    };
    let scale = if is_coolant { (COOLANT_SCALE.0, COOLANT_SCALE.1.max(limit as f32 + PAST_LIMIT)) } else { CHIP_SCALE };
    let Line { line, area, dot, scale } = draw_line(&session.history.line(id), scale);
    Temperature {
        name: name.into(),
        value: value.into(),
        unit: unit.into(),
        detail: detail.into(),
        mood: mood(if is_coolant { celsius.map_or(advice::Mood::Good, |now| advice::closeness(now, limit)) } else { advice::Mood::Good }),
        has_line: !line.is_empty(),
        line: line.into(),
        area: area.into(),
        dot: dot.unwrap_or(-1.0),
        limit: if is_coolant { down(limit as f32, scale) } else { -1.0 },
        limit_text: format!("Limit {}", units::temperature(limit, fahrenheit, 0)).into(),
        spare: spare.into(),
        spoken: spoken.into(),
    }
}

/// What stands on a pump or a fan. `now` is what was measured, if that is fresh.
pub fn part_words(channel: &ChannelState, now: Option<&ChannelState>, name: String) -> PartWords {
    let is_pump = channel.kind == ChannelKind::Pump;
    let key = nocue_core::config::channel_key(&channel.device_id, &channel.key);
    let Some(now) = now else {
        return PartWords { key, spoken: name.clone(), name, ..Default::default() };
    };
    let is_stuck = hardware::is_stuck(now);
    let speed = match now.rpm {
        None => "No speed signal".into(),
        Some(0) if is_stuck => "Not turning".into(),
        Some(0) => "Stopped".into(),
        Some(rpm) => units::speed(rpm),
    };
    let power = now.duty.or(now.target).map_or("power unknown".into(), |p| format!("{} power", units::percent(p)));
    // There is only room for the number on a fan.
    let value = match now.rpm {
        None if is_pump => "Speed unknown".into(),
        None => String::new(),
        Some(0) if is_stuck => speed.clone(),
        Some(rpm) if !is_pump => units::number(f64::from(rpm), 0),
        Some(_) => speed.clone(),
    };
    PartWords { key, spoken: format!("{name}: {speed}, {power}"), name, value, is_stuck, has_own_effect: false }
}

/// What a pump with its fans, or a group of fans, does as a whole. Without names when there is only one.
fn cluster_words(cluster: &Cluster<'_>, names: Names<'_>, has_name: bool) -> GroupWords {
    let of = |kind| cluster.channels().filter(move |c| c.kind == kind);
    let powers: Vec<u8> = of(ChannelKind::Fan).filter_map(|c| c.duty.or(c.target)).collect();
    let pump = match cluster.pumps.as_slice() {
        [] => String::new(),
        [only] => only.rpm.map_or("Pump speed unknown".into(), |rpm| format!("Pump {}", units::speed(rpm))),
        several => format!("{} pumps", several.len()),
    };
    let fans = match (of(ChannelKind::Fan).count(), powers.iter().min(), powers.iter().max()) {
        (0, ..) => String::new(),
        (count, Some(least), Some(most)) if least == most => format!("{} at {most}%", names::count(count, "fan")),
        (count, Some(least), Some(most)) => format!("{} at {least} to {most}%", names::count(count, "fan")),
        (count, ..) => names::count(count, "fan"),
    };
    let stuck: Vec<String> = cluster.channels().filter(|c| hardware::is_stuck(c)).map(|c| names.channel(&c.device_id, &c.key)).collect();
    let problem = match stuck.len() {
        0 => String::new(),
        1 => format!("{} isn't turning", stuck[0]),
        _ => format!("{} aren't turning", names::list(&stuck)),
    };
    let words = [cluster.name.as_str(), &problem, &pump, &fans].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join(", ");
    // Below a pump by itself is how fast it turns.
    let has_name = has_name && !fans.is_empty();
    GroupWords {
        key: match cluster.device {
            Some(_) if cluster.radiators.len() == 1 && !cluster.group.is_empty() => format!("{}{}", speeds::GROUP, cluster.group),
            Some(device) => device.into(),
            None if cluster.group.is_empty() => speeds::FANS.into(),
            None => format!("{}{}", speeds::GROUP, cluster.group),
        },
        spoken: format!("{words}. Opens its speeds"),
        name: if has_name { cluster.name.clone() } else { String::new() },
        detail: match () {
            () if !has_name => String::new(),
            () if !problem.is_empty() => problem,
            () => fans,
        },
        has_own_effect: false,
    }
}

/// What there is to know about the devices that cool nothing: how full a battery is, and what a power supply delivers.
fn chips(session: &Session) -> Vec<Chip> {
    let Some(state) = session.state() else { return Vec::new() };
    let names = session.names();
    let all = devices::sorted(state).into_iter().filter(|(device, _)| device.connected);
    let chip = |device: &DeviceState| {
        if let Some(link) = super::power::linked(state, device) {
            return Some(Chip {
                id: device.id.as_str().into(),
                look: nocue_window::DeviceLook::Power,
                spoken: format!("{} estimated output {}, on {}", link.name, link.output, names.device(&device.id)).into(),
                name: link.name.into(),
                value: format!("≈ {}", link.output).into(),
                needs_attention: device.problem.is_some(),
            });
        }
        let (value, is_low) = match battery(session, device) {
            Some(full) => (units::reading("", full, SensorKind::Battery, false), is_nearly_empty(full)),
            None => (super::power::output(state, device)?, false),
        };
        let name = names.device(&device.id);
        let low = if is_low { ", nearly empty" } else { "" };
        Some(Chip {
            id: device.id.as_str().into(),
            look: look(device),
            spoken: format!("{name}: {value}{low}").into(),
            name: name.into(),
            value: value.into(),
            needs_attention: is_low || device.problem.is_some(),
        })
    };
    all.filter_map(|(device, _)| chip(device)).take(MOST_CHIPS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::service;

    #[test]
    fn long_lines_are_thinned_out() {
        let values: Vec<_> = (0..300).map(|i| Some(30.0 + (i % 2) as f32)).collect();
        let line = draw_line(&values, (20.0, 60.0)).line;
        assert!((90..=110).contains(&line.matches(['M', 'L']).count()), "{line}");
    }

    #[test]
    fn fans_say_what_they_do() {
        let fan = |rpm, duty| {
            let now = ChannelState { rpm, duty, target: duty, ..service::channel() };
            part_words(&now, Some(&now), "Fan 1".into())
        };
        let turning = fan(Some(890), Some(33));
        assert_eq!((turning.spoken.as_str(), turning.value.as_str()), ("Fan 1: 890 RPM, 33% power", "890"));
        assert_eq!((fan(Some(0), Some(33)).value.as_str(), fan(Some(0), Some(33)).is_stuck), ("Not turning", true));
        assert_eq!((fan(Some(0), Some(0)).value.as_str(), fan(Some(0), Some(0)).is_stuck), ("0", false));
        assert!(fan(Some(0), Some(0)).spoken.contains("Stopped"));
        assert_eq!((fan(None, None).spoken.as_str(), fan(None, None).value.as_str()), ("Fan 1: No speed signal, power unknown", ""));
        let away = part_words(&service::channel(), None, "Fan 1".into());
        assert_eq!((away.spoken.as_str(), away.value.as_str()), ("Fan 1", ""), "nothing is made up while nothing is measured");
    }

    #[test]
    fn what_stands_together_is_summed_up_in_a_few_words() {
        let of = |kind, key: &str, rpm, duty| ChannelState {
            device_id: "a:1".into(),
            key: key.into(),
            kind,
            rpm: Some(rpm),
            duty: Some(duty),
            ..service::channel()
        };
        let words = |channels: &[ChannelState]| {
            let (pumps, fans) = channels.iter().partition(|c| c.kind == ChannelKind::Pump);
            cluster_words(&Cluster { name: "Case fans".into(), pumps, fans, ..Cluster::default() }, Names::default(), true)
        };
        let mut all = vec![of(ChannelKind::Pump, "0", 2290, 70), of(ChannelKind::Fan, "1", 900, 35), of(ChannelKind::Fan, "2", 900, 35)];
        assert_eq!(words(&all).detail, "2 fans at 35%");
        assert!(words(&all).spoken.contains(&format!("Pump {}", units::speed(2290))));
        all[2].duty = Some(60);
        assert_eq!(words(&all).detail, "2 fans at 35 to 60%");
        assert_eq!(words(&all[1..2]).detail, "1 fan at 35%");
        let pump = words(&all[..1]);
        assert!(pump.name.is_empty() && pump.spoken.contains(&format!("Pump {}", units::speed(2290))), "its speed stands there: {pump:?}");
        all[1].rpm = Some(0);
        assert_eq!(words(&all).detail, "Fan 1 isn't turning");
        assert!(words(&all).spoken.contains("2 fans"), "the rest is still read out");
        all[2].rpm = Some(0);
        assert_eq!(words(&all).detail, "Fan 1 and Fan 2 aren't turning");
        let silent = ChannelState { rpm: None, ..all[0].clone() };
        assert_eq!(part_words(&silent, Some(&silent), "Pump".into()).value, "Speed unknown");
        assert!(words(&[silent]).spoken.contains("Pump speed unknown"), "nobody knows whether it runs");
    }
}
