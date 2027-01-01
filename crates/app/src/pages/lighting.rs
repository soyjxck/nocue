// SPDX-License-Identifier: GPL-3.0-or-later
//! The lights: a live picture of them, and what they do. A device or a single part of it can have an effect of its own.
//!
//! The stage shows everything there is. As long as that isn't too much, each part can be clicked. With more, a click chooses the device, and
//! the stage then shows only the parts of that one. So any of them is two clicks away, however many there are.

use std::{ops::Range, time::Duration};

use nocue_core::{
    color::Rgb,
    config::{EffectKind, EffectSettings, LightingConfig, MAX_COLORS},
    device::{LedShape, LedZone},
    lighting::LightingEngine,
    sensor::{SensorKind, SensorSnapshot},
    state::{ChannelState, CoolingStatus, SystemState},
};
use nocue_window::Image;
use nocue_window::{Choice, Effect, LightingData, MainWindow, StageData, Swatch};

use crate::{
    app::{Core, Cx},
    logic::{
        colors::Hsv,
        effects,
        groups::{self, Cluster},
        hardware,
        lights::Target,
        names,
        origin::{self, Origin, zone_key},
        session::{Pace, Session},
        units,
    },
    pages::{
        colors::{show_picker, swatch},
        cooling::number,
        scenery::{GroupWords, Item, PartWords, Room, Scenery, Shape, radiator},
        sensors::{self, Reader},
    },
    rows::{Rows, choice, index},
    stage::{Kind, Radiator, ring},
};

/// As fast as the service drives the real lights.
const FRAME: Duration = Duration::from_millis(33);
/// How large the sample of an effect is, in logical pixels, and how many LEDs it has.
const SAMPLE: f32 = 20.0;
const SAMPLE_LEDS: usize = 16;
const HOTTEST: f64 = 120.0;
/// More parts than this are too small to click when they are all on one stage.
const MOST_AT_ONCE: usize = 14;

/// Something with LEDs.
struct Part {
    /// "deviceId/zoneId"
    key: String,
    device: String,
    zone: LedZone,
    kind: Kind,
}

#[derive(Default)]
pub struct LightingPage {
    target: Target,
    /// The one chosen last stays within reach.
    last: Target,
    color: Option<usize>,
    picked: Hsv,
    /// The effect under the mouse.
    hot: Option<usize>,
    /// Kept while the service restarts. Those of one device come one after the other.
    parts: Vec<Part>,

    /// The parts that are on the stage, in the order in which they stand there.
    on_stage: Vec<usize>,
    pub scenery: Scenery,
    /// They stand still, and move under the mouse. Made for the scale beside them.
    samples: Vec<(EffectSettings, Image)>,
    sample_scale: f32,
    /// The moment at which each effect shows the most of itself, for the speed beside them.
    moments: Vec<Duration>,
    moments_speed: u8,

    devices: Rows<Choice>,
    targets: Rows<Choice>,
    effects: Rows<Effect>,
    colors: Rows<Swatch>,
    sensors: Rows<Choice>,
}

/// What the decisions about targets go by. Without it nobody knows of any device.
fn hardware(session: &Session) -> &SystemState {
    static NOTHING: std::sync::LazyLock<SystemState> = std::sync::LazyLock::new(SystemState::default);
    session.hardware().unwrap_or(&NOTHING)
}

impl LightingPage {
    // What the user does

    /// A device from the list, a part from the stage, or one of the targets above the effects.
    pub fn choose_part(&mut self, key: String) {
        let target = Target::from_key(&key);
        // Clicking the chosen part again goes back to where it came from.
        self.target = match target {
            Target::Part(device, _) if target_is(&self.target, &key) => {
                if self.is_many() {
                    Target::Device(device)
                } else {
                    Target::Everything
                }
            }
            target => target,
        };
        if self.target != Target::Everything {
            self.last = self.target.clone();
        }
        self.color = None;
    }

    /// Chooses a device from outside this page.
    pub fn choose_device(&mut self, device: &str) {
        self.choose_part(device.into());
    }

    /// Back to what the others do.
    pub fn follow_others(&mut self, cx: &mut Cx<'_>) {
        let (now, target) = (cx.now(), self.target.clone());
        cx.core.session.change_lighting(Pace::Click, now, |config| target.follow(config));
    }

    pub fn identify(&mut self, cx: &mut Cx<'_>) {
        if let Some(zone) = self.target.light(hardware(&cx.core.session)) {
            cx.flash(zone);
        }
    }

    pub fn set_on(&mut self, cx: &mut Cx<'_>, on: bool) {
        let now = cx.now();
        cx.core.session.change_lighting(Pace::Click, now, |config| config.enabled = on);
    }

    pub fn set_brightness(&mut self, cx: &mut Cx<'_>, percent: i32) {
        let now = cx.now();
        cx.core.session.change_lighting(Pace::Drag, now, |config| config.brightness = percent_of(percent));
    }

    pub fn choose_effect(&mut self, cx: &mut Cx<'_>, id: &str) {
        if let Some(kind) = EffectKind::ALL.into_iter().find(|kind| kind.name() == id) {
            self.color = None;
            self.change(cx, Pace::Click, |effect| *effect = effects::dress(effect, kind));
        }
    }

    /// The mouse is over an effect, or has left the one with this number.
    pub fn hover(&mut self, effect: i32) {
        match usize::try_from(effect) {
            Ok(entered) => self.hot = Some(entered),
            Err(_) if self.hot == usize::try_from(-1 - effect).ok() => self.hot = None,
            Err(_) => return,
        }
        // The one that was left stands still again.
        self.samples.clear();
    }

    pub fn choose_color(&mut self, place: Option<usize>) {
        self.color = if self.color == place { None } else { place };
    }

    pub fn add_color(&mut self, cx: &mut Cx<'_>) {
        let Some(effect) = self.effect(&cx.core.session) else { return };
        let used = effects::used(effect);
        if used.len() < *effect.kind.colors().end() {
            let (count, next) = (used.len(), effects::another(used));
            self.color = Some(count);
            self.change(cx, Pace::Click, |effect| {
                effect.colors.truncate(count);
                effect.colors.push(next);
            });
        }
    }

    pub fn remove_color(&mut self, cx: &mut Cx<'_>, place: Option<usize>) {
        let (Some(place), Some(effect)) = (place, self.effect(&cx.core.session)) else { return };
        let count = effects::used(effect).len();
        if place < count && count > *effect.kind.colors().start() {
            self.color = None;
            self.change(cx, Pace::Click, |effect| {
                effect.colors.truncate(count);
                effect.colors.remove(place);
            });
        }
    }

    pub fn pick(&mut self, cx: &mut Cx<'_>, pick: impl FnOnce(Hsv) -> Hsv) {
        let Some(place) = self.color else { return };
        self.picked = pick(self.picked);
        let color = self.picked.into();
        self.change(cx, Pace::Drag, |effect| {
            if let Some(slot) = effect.colors.get_mut(place) {
                *slot = color;
            }
        });
    }

    pub fn choose_sensor(&mut self, cx: &mut Cx<'_>, id: String) {
        self.change(cx, Pace::Click, |effect| effect.sensor_id = id);
    }

    pub fn set_cold(&mut self, cx: &mut Cx<'_>, degrees: i32) {
        let celsius = units::to_celsius(f64::from(degrees), cx.core.session.fahrenheit());
        self.change(cx, Pace::Drag, |effect| effect.low = celsius);
    }

    pub fn set_hot(&mut self, cx: &mut Cx<'_>, degrees: i32) {
        let celsius = units::to_celsius(f64::from(degrees), cx.core.session.fahrenheit());
        self.change(cx, Pace::Drag, |effect| effect.high = celsius);
    }

    pub fn set_speed(&mut self, cx: &mut Cx<'_>, speed: i32) {
        self.change(cx, Pace::Drag, |effect| effect.speed = percent_of(speed));
    }

    pub fn set_backwards(&mut self, cx: &mut Cx<'_>, on: bool) {
        self.change(cx, Pace::Click, |effect| effect.reverse = on);
    }

    /// Something without an effect of its own gets a copy of the one it follows, with the change in it.
    fn change(&mut self, cx: &mut Cx<'_>, pace: Pace, change: impl FnOnce(&mut EffectSettings)) {
        let (now, target) = (cx.now(), self.target.clone());
        // Whatever the service last saw is enough here, and it must not change under the hands of the session.
        let hardware = hardware(&cx.core.session).clone();
        cx.core.session.change_lighting(pace, now, |config| change(target.effect_mut(config, &hardware)));
    }

    /// What the target does now.
    fn effect<'a>(&self, session: &'a Session) -> Option<&'a EffectSettings> {
        Some(self.target.effect(session.lighting()?, hardware(session)).1)
    }

    // What to show

    pub fn show(&mut self, cx: &mut Cx<'_>, window: &MainWindow) {
        let data = window.global::<LightingData>();
        let session = &cx.core.session;
        let (hardware, names, fahrenheit) = (hardware(session), session.names(), session.fahrenheit());
        self.remember_parts(session);

        let usual = LightingConfig::default();
        let config = session.lighting().unwrap_or(&usual);
        data.set_is_on(config.enabled && session.lighting().is_some());
        data.set_brightness(config.brightness.into());
        data.set_can_undo(session.can_undo_lighting());
        data.set_has_lights(!self.parts.is_empty());
        data.set_no_lights(no_lights(session.state()).into());

        let chosen = self.target.key();
        self.show_stage(session, config, window);
        data.set_shows_devices(self.shows_devices());
        data.set_selected_part(index(self.shown().position(|p| p.key == chosen)));
        // The list of devices, for going from one to the next.
        let devices = self.parts.chunk_by(|a, b| a.device == b.device).map(|parts| parts[0].device.as_str());
        let devices = devices.filter(|_| self.is_many()).map(|id| choice(id, names.device(id), what_it_does(config, hardware, id)));
        let device = self.target.device().unwrap_or_default();
        data.set_devices(self.devices.choices(devices.collect::<Vec<_>>(), device));

        // The way from everything to what is chosen, or was chosen last.
        let last = if self.target == Target::Everything { &self.last } else { &self.target };
        let mut way = vec![Target::Everything];
        if let Some(device) = last.device() {
            let whole = Target::Device(device.into());
            // Where there is a list of devices, that is the way to this one.
            if !self.is_many() && (*last == whole || config.zone_overrides.contains_key(device)) {
                way.push(whole);
            }
            if matches!(last, Target::Part(..)) {
                way.push(last.clone());
            }
        }
        data.set_targets(self.targets.choices(way.iter().map(|t| choice(t.key(), t.name(hardware, names), "")), &chosen));
        let (origin, effect) = self.target.effect(config, hardware);
        let note = self.target.note(config, hardware, names);
        data.set_note(match () {
            () if !note.is_empty() => note,
            () if self.is_many() => "Choose a device to give it an effect of its own.".into(),
            () => "Click a part in the picture to give it an effect of its own.".into(),
        });
        data.set_can_follow(self.target.can_follow(config));
        data.set_follow_label(self.target.follow_label(config, names));
        let is_flashing = cx.shell.flashing.is_some();
        data.set_has_light(self.target.light(hardware).is_some());
        data.set_can_identify(!is_flashing && session.can_change());
        data.set_identify_label(if is_flashing { "Flashing…" } else { "Identify" }.into());

        let (fewest, most) = (*effect.kind.colors().start(), *effect.kind.colors().end());
        // Something that follows the others has no effect chosen for itself.
        let is_following = self.target != Target::Everything && origin != Origin::Own;
        data.set_effect(index(EffectKind::ALL.iter().position(|kind| *kind == effect.kind && !is_following)));

        let used = effects::used(effect);
        self.color = self.color.filter(|i| *i < used.len());
        data.set_has_colors(most > 0);
        data.set_colors_title(match (most, effect.kind) {
            (1, _) => "Colour".into(),
            (_, EffectKind::Temperature) => "Colours, cold to hot".into(),
            _ => "Colours".into(),
        });
        data.set_colors(self.colors.show(used.iter().enumerate().map(|(i, color)| {
            let place = if used.len() > 1 { format!("Colour {} of {}", i + 1, used.len()) } else { "Colour".into() };
            swatch(*color, "", &place)
        })));
        data.set_color(index(self.color));
        data.set_can_add_color(used.len() < most);
        let is_full = most >= MAX_COLORS && used.len() >= most;
        data.set_colors_note(if is_full { format!("{MAX_COLORS} colours are the most an effect can have.") } else { String::new() });
        data.set_can_remove_color(used.len() > fewest);
        if let Some(color) = self.color.and_then(|i| used.get(i)) {
            self.picked = self.picked.moved_to(*color);
            show_picker(window, self.picked);
        }

        data.set_is_temperature(effect.kind == EffectKind::Temperature);
        if effect.kind == EffectKind::Temperature {
            let list = sensors::list(session, |s| s.kind == SensorKind::Temperature, &effect.sensor_id, Reader::Other);
            data.set_sensors(self.sensors.choices(list, &effect.sensor_id));
            let shown = |celsius| units::from_celsius(celsius, fahrenheit).round() as i32;
            let number = |value, least, most| number(value, least, most, units::symbol(fahrenheit));
            data.set_cold(number(shown(effect.low), 0, shown(effect.high) - 1));
            data.set_hot(number(shown(effect.high), shown(effect.low) + 1, shown(HOTTEST)));
        }
        data.set_has_speed(effect.kind.has_speed());
        data.set_speed(effect.speed.into());
        data.set_has_direction(effect.kind.has_direction());
        data.set_is_backwards(effect.reverse);
        data.set_has_nothing(most == 0 && !effect.kind.has_speed());
    }

    fn remember_parts(&mut self, session: &Session) {
        let Some(state) = session.hardware() else { return };
        // Nothing real has more. The numbers come from another program, and memory is set aside for them.
        let is_sane = |z: &&LedZone| z.count <= 1000 && z.offset <= 10_000;
        let zones = || state.devices.iter().flat_map(|d| d.zones.iter().filter(is_sane).map(move |z| (d, z)));
        let is_same = zones().count() == self.parts.len() && zones().zip(&self.parts).all(|((d, z), p)| d.id == p.device && *z == p.zone);
        if !is_same {
            let part = |device: &str, zone: &LedZone| Part {
                key: zone_key(device, &zone.id),
                device: device.into(),
                zone: zone.clone(),
                kind: Kind::of(zone, hardware::channel_with_light(state, device, &zone.id).map(|c| c.kind)),
            };
            self.parts = zones().map(|(device, zone)| part(&device.id, zone)).collect();
        }
        // Whatever was chosen may have been unplugged.
        for target in [&mut self.target, &mut self.last] {
            if !target.is_there(state) {
                *target = Target::Everything;
            }
        }
    }

    /// Whether there are too many parts for one stage. A keyboard needs one for itself.
    fn is_many(&self) -> bool {
        self.parts.len() > MOST_AT_ONCE || self.parts.iter().any(|p| matches!(p.kind, Kind::Field { .. }))
    }

    /// The stage shows whole devices, and a click chooses one of them.
    fn shows_devices(&self) -> bool {
        self.is_many() && self.target.device().is_none()
    }

    /// Everything, or what belongs to the chosen device.
    fn stage_parts(&self) -> Range<usize> {
        let Some(device) = self.target.device().filter(|_| self.is_many()) else { return 0..self.parts.len() };
        let is_chosen = |p: &Part| p.device == device;
        let first = self.parts.iter().position(is_chosen).unwrap_or(0);
        first..first + self.parts.iter().filter(|p| is_chosen(p)).count()
    }

    fn show_stage(&mut self, session: &Session, config: &LightingConfig, window: &MainWindow) {
        let (hardware, names) = (hardware(session), session.names());
        let mut left: Vec<usize> = self.stage_parts().collect();
        // Each with the device it is about, if it is about one.
        let mut blocks: Vec<(Vec<usize>, Vec<Radiator>, &str)> = Vec::new();
        if !self.shows_devices() {
            // As on the home page: whatever is mounted together stands together.
            for cluster in groups::clusters(hardware, session.groups(), names) {
                let (parts, radiators) = self.take(&cluster, &mut left, hardware);
                blocks.push((parts, radiators, cluster.device.unwrap_or_default()));
            }
        }
        while let Some(first) = left.first() {
            let device = self.parts[*first].device.as_str();
            let mut of_device: Vec<usize> = left.iter().copied().filter(|i| self.parts[*i].device == device).collect();
            left.retain(|i| self.parts[*i].device != device);
            let cluster = groups::mounted(device, hardware, session.groups(), names);
            let (mut parts, radiators) = self.take(&cluster, &mut of_device, hardware);
            // What is in no pump and no fan.
            parts.append(&mut of_device);
            blocks.push((parts, radiators, device));
        }
        blocks.retain(|(parts, ..)| !parts.is_empty());

        let (mut shapes, mut groups, mut words) = (Vec::new(), Vec::new(), Vec::new());
        self.on_stage.clear();
        for (parts, radiators, device) in blocks {
            let (name, detail) = (names.device(device), what_it_does(config, hardware, device));
            groups.push(GroupWords {
                key: device.into(),
                spoken: format!("{name}. {detail}"),
                name,
                detail,
                has_own_effect: origin::has_own_light(config, device),
            });
            let of = |i: &usize| &self.parts[*i];
            shapes.push(Shape { items: parts.iter().map(of).map(|part| Item::lit(part.kind, &part.zone)).collect(), radiators });
            words.extend(parts.iter().map(of).map(|part| {
                let (name, has_own_effect) = (names.zone(&part.device, &part.zone), config.zone_overrides.contains_key(&part.key));
                let spoken = if has_own_effect { format!("{name}, has its own effect") } else { name.clone() };
                PartWords { key: part.key.clone(), name, spoken, has_own_effect, ..Default::default() }
            }));
            self.on_stage.extend(parts);
        }
        let room = if self.shows_devices() { Room::Grid } else { Room::Stage };
        self.scenery.is_live = true;
        self.scenery.set(shapes, room, window.scale_factor());
        self.scenery.show(&window.global::<StageData>(), groups, words);
    }

    /// The lit parts of a cluster in its order, taken out of those that are left, and what is on its radiators.
    fn take(&self, cluster: &Cluster<'_>, left: &mut Vec<usize>, hardware: &SystemState) -> (Vec<usize>, Vec<Radiator>) {
        let mut take = |channels: &[&ChannelState]| -> Vec<usize> {
            let light_of = |channel: &&ChannelState| {
                let is_in = |i: &usize| {
                    let part = &self.parts[*i];
                    part.device == channel.device_id
                        && hardware::channel_with_light(hardware, &part.device, &part.zone.id).is_some_and(|c| c.key == channel.key)
                };
                let at = left.iter().position(is_in)?;
                Some(left.remove(at))
            };
            channels.iter().filter_map(light_of).collect()
        };
        let mut parts = take(&cluster.pumps);
        let mut radiators = Vec::new();
        for fans in &cluster.radiators {
            let lit = take(fans);
            radiators.push(radiator(lit.len(), cluster.room));
            parts.extend(lit);
        }
        parts.extend(take(&cluster.fans));
        (parts, radiators)
    }

    fn shown(&self) -> impl Iterator<Item = &Part> {
        self.on_stage.iter().filter_map(|i| self.parts.get(*i))
    }

    /// The pictures are the largest thing this page holds.
    pub fn rest(&mut self) {
        self.scenery.rest();
        self.hot = None;
        self.color = None;
    }

    /// One frame of everything that moves. Says how soon the next one is due.
    pub fn draw(&mut self, cx: &mut Cx<'_>, window: &MainWindow) -> Option<Duration> {
        let stage = self.draw_lights(cx, window);
        let samples = self.draw_samples(cx.core, window);
        [stage, samples].into_iter().flatten().min()
    }

    fn draw_samples(&mut self, core: &Core, window: &MainWindow) -> Option<Duration> {
        let effect = self.effect(&core.session)?;
        let (engine, readings) = (&*core.parts.lighting, core.session.readings());
        let scale = window.scale_factor();
        if self.sample_scale != scale {
            (self.samples, self.sample_scale) = (Vec::new(), scale);
        }
        if self.moments.is_empty() || self.moments_speed != effect.speed {
            self.moments = EffectKind::ALL.into_iter().map(|kind| best_moment(engine, kind, effect.speed)).collect();
            self.moments_speed = effect.speed;
        }
        let pixels = (SAMPLE * scale).round() as u32;
        let mut is_moving = false;
        for (i, kind) in EffectKind::ALL.into_iter().enumerate() {
            let dressed = effects::dress(effect, kind);
            let is_hot = self.hot == Some(i) && kind.has_speed();
            is_moving |= is_hot;
            if is_hot || self.samples.get(i).is_none_or(|(of, _)| *of != dressed) {
                let at = if is_hot { core.now() } else { self.moments.get(i).copied().unwrap_or_default() };
                let image = ring(&sample(engine, &dressed, readings, at), pixels);
                match self.samples.get_mut(i) {
                    Some(slot) => *slot = (dressed, image),
                    None => self.samples.push((dressed, image)),
                }
            }
        }
        let pills = EffectKind::ALL.iter().zip(&self.samples).map(|(kind, (_, sample))| Effect {
            id: kind.name().into(),
            name: kind.name().into(),
            sample: sample.clone(),
        });
        window.global::<LightingData>().set_effects(self.effects.show(pills));
        is_moving.then_some(FRAME)
    }

    /// The hardware on the stage, lit as it is at this moment.
    fn draw_lights(&mut self, cx: &mut Cx<'_>, window: &MainWindow) -> Option<Duration> {
        let session = &cx.core.session;
        let (engine, config, readings, now) = (&*cx.core.parts.lighting, session.lighting()?, session.readings(), cx.core.now());
        // An effect runs across all parts of a device, so it is drawn for the whole of it.
        let mut frames: Vec<(&str, Vec<Rgb>)> = Vec::new();
        let mut is_still = true;
        for device in self.parts.chunk_by(|a, b| a.device == b.device) {
            let id = device[0].device.as_str();
            if !self.shown().any(|part| part.device == id) {
                continue;
            }
            let zones: Vec<LedZone> = device.iter().map(|p| p.zone.clone()).collect();
            let mut frame = vec![Rgb::BLACK; zones.iter().map(|z| z.offset + z.count).max().unwrap_or(0)];
            engine.render(config, id, &zones, readings, now, &mut frame);
            is_still &= engine.is_still(config, id, &zones);
            frames.push((id, frame));
        }
        let lit = |part: &Part| {
            let frame = frames.iter().find(|(id, _)| *id == part.device).map(|(_, frame)| frame.as_slice()).unwrap_or_default();
            frame.get(part.zone.offset..part.zone.offset + part.zone.count).unwrap_or_default().to_vec()
        };
        let leds: Vec<Vec<Rgb>> = self.shown().map(lit).collect();
        // What the screen on the pump shows, so that the picture looks like the real thing.
        let screen = self.screen_on_pump(session);
        let size = screen.and_then(|(pump, screen)| Some((pump, screen, self.scenery.face_size(pump)?)));
        let pump = size.as_ref().map(|(pump, ..)| *pump);
        let face_next = size.and_then(|(_, screen, size)| cx.preview.draw(cx.core, Some(&screen), size)).map(|(_, next)| next);
        let face = cx.preview.face().filter(|_| face_next.is_some());
        let faces: Vec<_> = pump.zip(face).into_iter().collect();
        self.scenery.draw(&window.global::<StageData>(), &leds, &faces);
        [(!is_still).then_some(FRAME), face_next].into_iter().flatten().min()
    }

    /// The first pump on the stage with a screen that is on, and which screen that is.
    fn screen_on_pump(&self, session: &Session) -> Option<(usize, String)> {
        let state = session.state()?;
        let is_on = |id: &str| session.screen_of(Some(id)).is_some_and(|s| s.enabled);
        let pumps = self.shown().enumerate().filter(|(_, part)| part.kind == Kind::Pump);
        let mut screens = pumps.filter_map(|(i, part)| Some((i, hardware::screen_on(state, &part.device)?.id.clone())));
        screens.find(|(_, id)| is_on(id))
    }
}

/// Whether a key is that of what is chosen already.
fn target_is(target: &Target, key: &str) -> bool {
    target.key() == key
}

/// What a device does, in a few words: the name of its effect, or that it does what everything does.
fn what_it_does(config: &LightingConfig, hardware: &SystemState, id: &str) -> String {
    let parts = config.zone_overrides.keys().filter(|key| key.as_str() != id && origin::belongs_to(key, id)).count();
    match (Target::Device(id.into()).effect(config, hardware), parts) {
        ((Origin::Own, effect), _) => effect.kind.name().to_string(),
        (_, 0) => "Same as everything".into(),
        (_, parts) => format!("{} of its own", names::count(parts, "effect")),
    }
}

fn percent_of(value: i32) -> u8 {
    u8::try_from(value.clamp(0, 100)).unwrap_or(100)
}

fn no_lights(state: Option<&SystemState>) -> &'static str {
    match state {
        None => "Waiting for the noCUE service.",
        Some(state) if state.cooling == CoolingStatus::Blocked => {
            "Another program is controlling the lights. The home page shows what to do."
        }
        // No cable helps there: the service only reads.
        #[cfg(target_os = "linux")]
        Some(_) => "No lights found. noCUE can't control lights on Linux yet.",
        #[cfg(windows)]
        Some(_) => "No lights found. Check the cooler's USB cable.",
    }
}

/// An effect on a small ring.
fn sample(engine: &dyn LightingEngine, effect: &EffectSettings, readings: &SensorSnapshot, time: Duration) -> [Rgb; SAMPLE_LEDS] {
    let zone = |count| [LedZone { id: "fan1".into(), name: String::new(), shape: LedShape::Ring, offset: 0, count, places: Vec::new() }];
    // Slow effects would hardly move in the short time the mouse is there.
    let config = LightingConfig { effect: EffectSettings { speed: effect.speed.max(40), ..effect.clone() }, ..Default::default() };
    let mut leds = [Rgb::BLACK; SAMPLE_LEDS];
    if effect.kind == EffectKind::Temperature {
        // One reading would be one colour. The sample shows the whole range instead.
        for (i, led) in leds.iter_mut().enumerate() {
            let value = effect.low + (effect.high - effect.low) * i as f64 / (SAMPLE_LEDS - 1) as f64;
            let readings = SensorSnapshot { at: readings.at, values: [(effect.sensor_id.clone(), value)].into() };
            engine.render(&config, "sample", &zone(1), &readings, time, std::slice::from_mut(led));
        }
    } else {
        engine.render(&config, "sample", &zone(SAMPLE_LEDS), readings, time, &mut leds);
    }
    leds
}

/// The moment that shows the most of an effect: some of them are dark half of the time, and others only have one colour now and then. By
/// the usual colours, so that it stays the same whatever the user chooses.
fn best_moment(engine: &dyn LightingEngine, kind: EffectKind, speed: u8) -> Duration {
    let usual = EffectSettings { speed, ..EffectSettings::usual(kind) };
    let worth = |time: Duration| {
        let leds = sample(engine, &usual, &SensorSnapshot::default(), time);
        let bright: u32 = leds.iter().map(|led| u32::from(led.r.max(led.g).max(led.b))).sum();
        let differ = |a: u8, b: u8| u32::from(a.abs_diff(b));
        let changes: u32 = leds.windows(2).map(|w| differ(w[0].r, w[1].r) + differ(w[0].g, w[1].g) + differ(w[0].b, w[1].b)).sum();
        bright + changes.min(1200)
    };
    // No longer than a short flash apart, for a few seconds.
    let moments = (0..150).map(|i| Duration::from_millis(500 + i * 40));
    // The first of the best ones: `max_by_key` alone would pick the last.
    moments.rev().max_by_key(|time| worth(*time)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_effect_has_a_sample_that_shows_something() {
        let (engine, readings) = (nocue_engine::Effects::new(), SensorSnapshot::default());
        for kind in EffectKind::ALL.into_iter().filter(|kind| *kind != EffectKind::Off) {
            for speed in [0, 40, 50, 100] {
                let effect = EffectSettings { speed, ..EffectSettings::usual(kind) };
                let leds = sample(&engine, &effect, &readings, best_moment(&engine, kind, speed));
                assert!(leds.iter().any(|led| led.r.max(led.g).max(led.b) > 60), "{} at {speed}: {leds:?}", kind.name());
            }
        }
    }

    #[test]
    fn hovering_never_gets_stuck() {
        let mut page = LightingPage::default();
        page.hover(3);
        // The mouse goes straight to the next tile: entering may be reported before leaving.
        page.hover(4);
        page.hover(-1 - 3);
        assert_eq!(page.hot, Some(4));
        page.hover(-1 - 4);
        assert_eq!(page.hot, None);
    }
}
