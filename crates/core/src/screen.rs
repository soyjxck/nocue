// SPDX-License-Identifier: GPL-3.0-or-later
use std::{any::Any, ops::RangeInclusive, sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{
    color::Rgb,
    config::ScreenConfig,
    limit::Stop,
    sensor::{SensorInfo, SensorSnapshot},
    store::is_media_id,
};

/// The pump screen is a circle in a square of this many pixels.
pub const SCREEN_SIZE: usize = 480;

/// The largest JPEG it takes: it counts the packets of a picture, 1016 bytes each, in one byte.
pub const MAX_SCREEN_JPEG: usize = 256 * 1016;

/// Local time, as on a wall clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WallClock {
    pub year: u16,
    /// 1 to 12.
    pub month: u8,
    pub day: u8,
    /// 0 is Sunday.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millisecond: u16,
}

/// A decoded picture or animation, already cropped and scaled to the screen.
pub trait ScreenMedia: Send + Sync {
    fn frame_count(&self) -> usize;
    fn duration(&self) -> Duration;
    fn as_any(&self) -> &dyn Any;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaInfo {
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
}

/// Files come from users and are decoded in a service that runs as SYSTEM, so only with memory-safe decoders. Errors are for the user.
pub trait MediaLoader: Send + Sync {
    /// The largest square in the middle.
    fn load(&self, file: &[u8], stop: &Stop) -> Result<Arc<dyn ScreenMedia>, String>;

    /// As it is to lie on the screen: cut out of the original and scaled once, so that nothing gets blurry or lost, however often the user
    /// changes it. What the picture does not cover is clear.
    fn load_framed(&self, file: &[u8], _framing: Framing, stop: &Stop) -> Result<Arc<dyn ScreenMedia>, String> {
        self.load(file, stop)
    }

    /// Decodes every frame, so that nothing gets into the library that fails later.
    fn inspect(&self, file: &[u8], stop: &Stop) -> Result<MediaInfo, String>;
}

pub struct ScreenInput<'a> {
    pub config: &'a ScreenConfig,
    pub sensors: &'a SensorSnapshot,
    pub sensor_info: &'a [SensorInfo],
    pub media: Option<&'a Arc<dyn ScreenMedia>>,
    pub clock: WallClock,
    /// Drives animation, on the same scale as `SensorSnapshot::at`.
    pub time: Duration,
    pub fahrenheit: bool,
}

/// Draws the pump screen. One renderer per output, because readings glide to new values.
pub trait ScreenRenderer: Send {
    /// For the device, with the rotation applied. An unchanged picture is the same `Arc` as before, so `Arc::ptr_eq` tells
    /// whether there is anything new.
    fn render_jpeg(&mut self, input: &ScreenInput<'_>) -> Arc<[u8]>;

    /// For the preview: upright, premultiplied RGBA, clear outside the circle, `SCREEN_SIZE` squared times 4 bytes.
    fn render_pixels(&mut self, input: &ScreenInput<'_>) -> &[u8];

    /// How soon the picture will change: animation frame, next second or next sensor reading.
    fn next_change(&self, input: &ScreenInput<'_>) -> Duration;
}

/// How a picture lies on the screen. The default is the largest square in its middle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Framing {
    /// In percent. At 100 the picture just covers the screen.
    pub zoom: u16,
    /// From the middle of the screen to the middle of the picture, in pixels of the screen, to the right and down.
    pub x: i32,
    pub y: i32,
    /// In degrees, clockwise. How the screen itself is mounted is another matter: `ScreenConfig::rotation`.
    pub turn: u16,
}

impl Default for Framing {
    fn default() -> Self {
        Self { zoom: 100, x: 0, y: 0, turn: 0 }
    }
}

/// What `Framing::zoom` can be.
pub const ZOOM: RangeInclusive<u16> = 10..=300;
/// Things on one design, or over one picture.
pub const MAX_ELEMENTS: usize = 12;
/// Colours of one element.
pub const MAX_SHADES: usize = 4;
/// Characters in anything that is written on a screen.
pub const MAX_WORDS: usize = 40;

/// A face made of parts: one that comes with noCUE, one that the user has changed, or one out of a file from somebody else. It is only data, and
/// `within_limits` makes any of them safe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Design {
    pub name: String,
    /// Whoever made it, as they want to be called.
    pub author: String,
    /// For all elements without colours of their own. Shapes go from the first to the second.
    pub accent: Rgb,
    pub second: Rgb,
    pub text: Rgb,
    pub background: Background,
    /// In the order in which they are drawn.
    pub elements: Vec<Element>,
}

impl Default for Design {
    fn default() -> Self {
        Self {
            name: String::new(),
            author: String::new(),
            accent: Rgb::new(0x4C, 0xC2, 0xFF),
            second: Rgb::new(0x9B, 0x6B, 0xFF),
            text: Rgb::WHITE,
            background: Background::default(),
            elements: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Background {
    pub color: Rgb,
    /// The other end of a gradient.
    pub second: Rgb,
    pub gradient: Gradient,
    pub pattern: Pattern,
    /// An item in the media library. The colours can only be seen where it is clear or does not reach.
    pub media_id: Option<String>,
    pub framing: Framing,
    /// How much darker the picture is made, in percent.
    pub dim: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Gradient {
    #[default]
    None,
    /// From the top to the bottom.
    Down,
    /// From the middle to the rim.
    Round,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Pattern {
    #[default]
    None,
    /// Fine dark lines, as on an old monitor.
    Lines,
    Grid,
    Dots,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ElementKind {
    /// A reading in figures, with its name and its unit.
    #[default]
    Number,
    /// Part of a ring that is filled as far as the reading goes.
    Arc,
    /// From left to right, or from the bottom to the top if it is higher than wide.
    Bar,
    /// Fills a round vessel up to the reading, and has waves.
    Liquid,
    /// The last minute of a reading, or however long.
    Graph,
    Text,
    Clock,
}

/// One thing on a design, or over a picture. All measures are pixels of the screen, and 0 always means the usual one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Element {
    pub kind: ElementKind,
    /// From the middle of the screen to the middle of this, to the right and down. For anything written, `align` says what `x` is.
    pub x: i32,
    pub y: i32,
    /// For anything written the most it may take: longer ones get smaller, and are then cut.
    pub width: u32,
    /// For anything written the height of a digit or a capital. `Arc`, `Liquid` and the hands of a `Clock` are round and only have a width.
    pub height: u32,
    /// Of the line of an `Arc`, a `Graph` or the hands of a `Clock`.
    pub thickness: u32,
    /// For `Arc`: where it begins, in degrees clockwise from the top.
    pub from: i32,
    /// For `Arc`: how far it goes from there, in degrees. The other way round if it is negative. 0 is all the way.
    pub sweep: i32,
    /// For `Arc` and `Bar`: how many pieces it is cut into.
    pub segments: u32,
    /// Empty for none. An `Arc` or a `Bar` is always full then: a decoration.
    pub sensor_id: String,
    /// Where the scale begins and ends, in the unit of the sensor and in Celsius. `None` is what is usual for the sensor.
    pub low: Option<f64>,
    pub high: Option<f64>,
    /// What a `Text` says. For `Number` what the reading is called: `None` for the usual name of the sensor, and nothing at all if it is empty.
    pub text: Option<String>,
    /// For `Number`: its name stands above and not below.
    pub is_name_above: bool,
    pub hides_unit: bool,
    pub align: Align,
    pub typeface: Typeface,
    /// One, or several to go through. None are those of the design.
    pub colors: Vec<Rgb>,
    pub coloring: Coloring,
    /// For `Arc`, `Bar` and `Liquid`: where it is still empty. `None` is a shade that can hardly be seen.
    pub track: Option<Rgb>,
    /// The light it throws on what is around it, in percent.
    pub glow: u8,
    /// How fast a `Liquid`, or an `Arc` without a sensor, moves: 1 is slow, 3 is fast and 0 stands still.
    pub motion: u8,
    /// For `Graph`: how far back it goes.
    pub seconds: u32,
    pub clock: ClockStyle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Align {
    #[default]
    Middle,
    Left,
    Right,
}

/// All of them are there on every Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Typeface {
    /// As on the other faces.
    #[default]
    Plain,
    Light,
    Narrow,
    /// Every character is equally wide, as in a terminal.
    Mono,
}

/// Which of its colours something has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Coloring {
    /// All of them, from one end to the other. Anything written has the first.
    #[default]
    Along,
    /// One for the whole of it, which depends on the reading.
    Reading,
    /// The first. As a temperature gets too high it turns amber and then red.
    Heat,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClockStyle {
    #[default]
    Time,
    /// With seconds.
    Seconds,
    Date,
    Hands,
}

/// For `skip_serializing_if`: what is as usual does not have to be written down.
pub fn is_usual<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl Framing {
    pub fn within_limits(self) -> Self {
        // Far enough to look at the end of a picture that is sixty times as wide as it is high.
        const FAR: i32 = 50_000;
        Self {
            zoom: self.zoom.clamp(*ZOOM.start(), *ZOOM.end()),
            x: self.x.clamp(-FAR, FAR),
            y: self.y.clamp(-FAR, FAR),
            turn: self.turn % 360,
        }
    }
}

impl Design {
    /// Safe to use, whatever it was before: every number within its range, lists and texts not too long.
    pub fn within_limits(self) -> Self {
        let Background { media_id, framing, dim, .. } = self.background;
        Self {
            name: words(&self.name),
            author: words(&self.author),
            background: Background {
                media_id: media_id.filter(|id| is_media_id(id)),
                framing: framing.within_limits(),
                dim: dim.min(100),
                ..self.background
            },
            elements: Element::all_within_limits(self.elements),
            ..self
        }
    }
}

impl Element {
    pub fn all_within_limits(elements: Vec<Self>) -> Vec<Self> {
        elements.into_iter().take(MAX_ELEMENTS).map(Self::within_limits).collect()
    }

    fn within_limits(self) -> Self {
        const SIZE: i32 = SCREEN_SIZE as i32;
        let most = |number: u32, most: i32| number.min(most.unsigned_abs());
        // A scale needs two different ends.
        let sane = |end: Option<f64>| end.filter(|end| end.is_finite()).map(|end| end.clamp(-1e6, 1e6));
        let (low, high) = (sane(self.low), sane(self.high));
        let is_scale = low.zip(high).is_none_or(|(low, high)| high - low >= 0.01);
        let mut colors = self.colors;
        colors.truncate(MAX_SHADES);
        Self {
            x: self.x.clamp(-SIZE, SIZE),
            y: self.y.clamp(-SIZE, SIZE),
            width: most(self.width, 2 * SIZE),
            height: most(self.height, 2 * SIZE),
            thickness: most(self.thickness, SIZE / 2),
            from: self.from % 360,
            sweep: self.sweep.clamp(-360, 360),
            segments: most(self.segments, 120),
            sensor_id: self.sensor_id.chars().filter(|c| !c.is_control()).take(200).collect(),
            low: low.filter(|_| is_scale),
            high: high.filter(|_| is_scale),
            text: self.text.as_deref().map(words),
            colors,
            glow: self.glow.min(100),
            motion: self.motion.min(3),
            seconds: self.seconds.min(600),
            ..self
        }
    }
}

fn words(text: &str) -> String {
    text.trim().chars().filter(|c| !c.is_control()).take(MAX_WORDS).collect()
}
