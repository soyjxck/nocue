// SPDX-License-Identifier: GPL-3.0-or-later
//! The hardware on a stage, for the home page and for the lights: where everything stands, what is written on it, and its pictures.

use std::time::Duration;

use nocue_core::{
    color::Rgb,
    config::LightingConfig,
    device::{ChannelKind, LedShape, LedZone, Place as Key},
    state::{ChannelState, DeviceState, SystemState},
};
use nocue_window::{StageBody, StageData, StageGroup, StageHoses, StagePart};
use slint::Image;

use crate::{
    app::Core,
    logic::{groups::Cluster, hardware},
    preview::Stills,
    rows::Rows,
    stage::{Block, Face, Kind, Layout, Part, Place, Radiator, Stage, WORDS, arrange, grid, shelf},
};

/// Where the lights are only the looks of the hardware, they stand still at a moment that shows most effects well.
const LIT_AT: Duration = Duration::from_millis(2600);

/// Something to put on the stage.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: Kind,
    pub leds: usize,
    /// Where each LED of a keyboard is.
    pub keys: Vec<Key>,
}

impl Item {
    pub fn lit(kind: Kind, zone: &LedZone) -> Self {
        Self { kind, leds: zone.count, keys: zone.places.clone() }
    }

    pub fn dark(kind: Kind) -> Self {
        Self { kind, leds: 0, keys: Vec::new() }
    }
}

/// What stands together, and on which radiators the first of its fans are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub items: Vec<Item>,
    pub radiators: Vec<Radiator>,
}

impl Shape {
    /// Without a radiator.
    pub fn loose(items: Vec<Item>) -> Self {
        Self { items, radiators: Vec::new() }
    }
}

/// As the fans of a cluster are mounted. A radiator with more fans than it has room for in one row has them on both sides.
pub fn radiator(fans: usize, room: Option<usize>) -> Radiator {
    let columns = match room {
        Some(room) => room.min(fans),
        None if fans <= 4 => fans,
        None => fans.div_ceil(2),
    };
    Radiator { fans, columns: columns.max(1) }
}

pub fn radiators(cluster: &Cluster<'_>) -> Vec<Radiator> {
    cluster.radiators.iter().map(|fans| radiator(fans.len(), cluster.room)).collect()
}

/// How the lights of a device look while they stand still.
pub fn still_light(core: &Core, device: &DeviceState) -> Vec<Rgb> {
    let usual = LightingConfig::default();
    let config = core.session.lighting_now().unwrap_or(&usual);
    let mut frame = vec![Rgb::BLACK; device.zones.iter().map(|z| z.offset.saturating_add(z.count)).max().unwrap_or(0).min(MOST_LEDS)];
    core.parts.lighting.render(config, &device.id, &device.zones, core.session.readings(), LIT_AT, &mut frame);
    frame
}

/// Nothing real has more. The number comes from another program, and memory is set aside for it.
const MOST_LEDS: usize = 10_000;

/// What stands for a pump or a fan, and how it is lit.
pub fn channels(core: &Core, hardware: &SystemState, channels: &[&ChannelState]) -> (Vec<Item>, Vec<Vec<Rgb>>) {
    let mut frames: Vec<(&str, Vec<Rgb>)> = Vec::new();
    let mut lit = |channel: &ChannelState, zone: &LedZone| {
        let device = hardware.devices.iter().find(|d| d.id == channel.device_id)?;
        if frames.iter().all(|(id, _)| *id != device.id) {
            frames.push((&device.id, still_light(core, device)));
        }
        let (_, frame) = frames.iter().find(|(id, _)| *id == device.id)?;
        frame.get(zone.offset..zone.offset.saturating_add(zone.count)).map(<[Rgb]>::to_vec)
    };
    let of = |channel: &&ChannelState| {
        let kind = if channel.kind == ChannelKind::Pump { Kind::Pump } else { Kind::Fan };
        match hardware::light_in(hardware, channel).or_else(|| namesake(core, hardware, channel)) {
            Some(zone) => (Item::lit(kind, zone), lit(channel, zone).unwrap_or_default()),
            None => (Item::dark(kind), Vec::new()),
        }
    };
    channels.iter().map(of).unzip()
}

/// On some controllers the lights hang on other plugs than the fans, and nothing says which belongs to which. Unless somebody has given both
/// the same name.
fn namesake<'a>(core: &Core, hardware: &'a SystemState, channel: &ChannelState) -> Option<&'a LedZone> {
    let own = core.session.devices()?.get(&channel.device_id)?;
    let name = own.parts.get(&channel.key)?;
    let device = hardware.devices.iter().find(|d| d.id == channel.device_id)?;
    device.zones.iter().find(|zone| zone.shape == LedShape::Ring && own.parts.get(&zone.id) == Some(name))
}

/// Small pictures of pumps and fans, all of one size.
#[derive(Default)]
pub struct Portraits {
    items: Vec<Item>,
    /// How large they are in logical pixels, and the scale they were made for.
    of: (f32, f32),
    stage: Stage,
}

impl Portraits {
    pub fn draw(
        &mut self,
        core: &Core,
        stills: &mut Stills,
        hardware: &SystemState,
        all: &[&ChannelState],
        size: f32,
        scale: f32,
    ) -> Vec<Image> {
        let (items, leds) = channels(core, hardware, all);
        if self.items != items || self.of != (size, scale) {
            let place = Place { x: 0.0, y: 0.0, width: size, height: size };
            let parts: Vec<_> = items.iter().map(|item| Part { kind: item.kind, place, leds: item.leds, keys: &item.keys }).collect();
            self.stage = Stage::new(&parts, scale);
            (self.items, self.of) = (items, (size, scale));
        }
        let owners: Vec<&str> = all.iter().map(|c| c.device_id.as_str()).collect();
        let screens = screens(&self.stage, core, hardware, &owners);
        let leds: Vec<&[Rgb]> = leds.iter().map(Vec::as_slice).collect();
        let pictures = self.stage.draw(&leds, &stills.draw(core, &screens));
        self.stage.let_go(AT_ONCE);
        pictures
    }
}

/// Which screens are on show, on which part and how large. `owners` says for each part which device it is on. A device has its screen on its
/// first pump.
fn screens(stage: &Stage, core: &Core, hardware: &SystemState, owners: &[&str]) -> Vec<(usize, String, u32)> {
    let mut done: Vec<&str> = Vec::new();
    let mut all = Vec::new();
    for (part, owner) in owners.iter().enumerate() {
        let Some(size) = stage.face_size(part).filter(|_| !done.contains(owner)) else { continue };
        done.push(owner);
        let is_on = |screen: &&DeviceState| core.session.screen_now(&screen.id).is_some_and(|config| config.enabled);
        if let Some(screen) = hardware::screen_on(hardware, owner).filter(is_on) {
            all.push((part, screen.id.clone(), size));
        }
    }
    all
}

/// What is said about a part.
#[derive(Clone, Debug, Default)]
pub struct PartWords {
    pub key: String,
    pub name: String,
    pub spoken: String,
    /// How fast it turns.
    pub value: String,
    pub is_stuck: bool,
    pub has_own_effect: bool,
}

/// What is said about a device.
#[derive(Clone, Debug, Default)]
pub struct GroupWords {
    pub key: String,
    pub name: String,
    pub detail: String,
    pub spoken: String,
    pub has_own_effect: bool,
}

/// What everything is put into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Room {
    #[default]
    Stage,
    /// Something is written below the devices.
    StageWithWords,
    /// A cell with a name for every device, all of them in sight.
    Grid,
    /// A tile for every device, on as many screens as it takes.
    Shelf,
}

/// Where the lights stand still, the drawings behind the pictures are let go of at once. Where they move, a pause isn't the end yet.
const AT_ONCE: u32 = 1;
const AFTER_A_WHILE: u32 = 90;

#[derive(Default)]
pub struct Scenery {
    /// Of the stage, in logical pixels.
    size: (f32, f32),
    /// What is on it, and the scale the pictures were made for.
    shapes: Vec<Shape>,
    scale: f32,
    room: Room,
    /// The lights move by themselves.
    pub is_live: bool,
    layout: Layout,
    /// Made when it is needed, and again when something about it changes.
    stage: Option<Stage>,
    groups: Rows<StageGroup>,
    parts: Rows<StagePart>,
    bodies: Rows<StageBody>,
    hoses: Rows<StageHoses>,
    pictures: Rows<Image>,
}

impl Scenery {
    pub fn resize(&mut self, width: f32, height: f32) {
        if self.size != (width, height) {
            self.size = (width, height);
            self.stage = None;
        }
    }

    pub fn set(&mut self, shapes: Vec<Shape>, room: Room, scale: f32) {
        if self.stage.is_some() && self.shapes == shapes && self.room == room && self.scale == scale {
            return;
        }
        (self.shapes, self.room, self.scale) = (shapes, room, scale);
        let block = |s: &Shape| Block { kinds: s.items.iter().map(|item| item.kind).collect(), radiators: s.radiators.clone() };
        let blocks: Vec<Block> = self.shapes.iter().map(block).collect();
        self.layout = match room {
            Room::Stage => arrange(&blocks, self.size, 0.0),
            Room::StageWithWords => arrange(&blocks, self.size, WORDS),
            Room::Grid => grid(&blocks, self.size),
            Room::Shelf => shelf(&blocks, self.size),
        };
        // Before the window has a size there is nothing to draw on.
        self.stage = (self.size.0 >= 1.0).then(|| {
            let items = self.shapes.iter().flat_map(|s| &s.items).zip(&self.layout.parts);
            let parts: Vec<_> =
                items.map(|(item, place)| Part { kind: item.kind, place: *place, leds: item.leds, keys: &item.keys }).collect();
            Stage::new(&parts, scale)
        });
    }

    /// Both lists are in the order in which the items were given.
    pub fn show(&self, data: &StageData<'_>, groups: Vec<GroupWords>, parts: Vec<PartWords>) {
        data.set_groups(self.groups.show(self.layout.groups.iter().zip(groups).map(|(group, words)| StageGroup {
            key: words.key.into(),
            name: words.name.into(),
            detail: words.detail.into(),
            spoken: words.spoken.into(),
            x: group.place.x,
            y: group.place.y,
            width: group.place.width,
            height: group.place.height,
            has_own_effect: words.has_own_effect,
            middle: group.middle,
            words_x: group.words.0,
            words_width: group.words.1,
        })));
        let bodies = self.layout.bodies.iter().map(|b| StageBody { x: b.x, y: b.y, width: b.width, height: b.height });
        data.set_bodies(self.bodies.show(bodies));
        data.set_hoses(
            self.hoses.show(self.layout.hoses.iter().map(|(path, thick)| StageHoses { path: path.as_str().into(), thick: *thick })),
        );
        // Where the pictures really are, which is on whole pixels. Before there are any, everything is at least there to be read out.
        let places: Vec<Place> = self.stage.as_ref().map_or_else(|| self.layout.parts.clone(), |stage| stage.places().collect());
        let kinds = self.shapes.iter().flat_map(|s| &s.items).map(|item| item.kind);
        data.set_parts(self.parts.show(places.into_iter().zip(kinds).zip(parts).map(|((place, kind), words)| StagePart {
            key: words.key.into(),
            name: words.name.into(),
            spoken: words.spoken.into(),
            x: place.x,
            y: place.y,
            width: place.width,
            height: place.height,
            is_round: matches!(kind, Kind::Pump | Kind::Dot),
            is_pump: kind == Kind::Pump,
            value: words.value.into(),
            is_stuck: words.is_stuck,
            has_own_effect: words.has_own_effect,
        })));
    }

    /// How large the picture of the screen on this pump has to be. `None` if it is no pump.
    pub fn face_size(&self, part: usize) -> Option<u32> {
        self.stage.as_ref()?.face_size(part)
    }

    /// Which screens are on show. `owners` says for each part which device it is on.
    pub fn screens(&self, core: &Core, hardware: &SystemState, owners: &[&str]) -> Vec<(usize, String, u32)> {
        self.stage.as_ref().map(|stage| screens(stage, core, hardware, owners)).unwrap_or_default()
    }

    /// `leds` are the colours of each part, in the order in which they were given, and `faces` are what the screens on the pumps show.
    pub fn draw(&mut self, data: &StageData<'_>, leds: &[Vec<Rgb>], faces: &[(usize, Face<'_>)]) {
        let leds: Vec<&[Rgb]> = leds.iter().map(Vec::as_slice).collect();
        let pictures = self.stage.as_mut().map(|stage| {
            let pictures = stage.draw(&leds, faces);
            stage.let_go(if self.is_live { AFTER_A_WHILE } else { AT_ONCE });
            pictures
        });
        data.set_pictures(self.pictures.show(pictures.unwrap_or_default()));
    }

    /// The pictures are the largest thing here.
    pub fn rest(&mut self) {
        self.stage = None;
        self.pictures.show([]);
    }
}
