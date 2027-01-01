// SPDX-License-Identifier: GPL-3.0-or-later
use std::{collections::BTreeMap, ops::RangeInclusive, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{
    color::Rgb,
    device::{ChannelKind, CoolingChannel},
    option::Options,
    scene::{Chosen, Scene},
    screen::{Design, Element, Framing, is_usual},
    sensor::ids,
};

pub const CONFIG_VERSION: u32 = 1;

// The app should not offer more than this, because `ConfigRules::normalize` would take it away again: extra profiles and colours are dropped,
// extra points merged and long names cut.
pub const MAX_PROFILES: usize = 50;
/// In one curve.
pub const MAX_POINTS: usize = 16;
/// In one effect.
pub const MAX_COLORS: usize = 8;
/// Characters in the name of a profile.
pub const MAX_NAME: usize = 60;
pub const MAX_GROUPS: usize = 50;
/// In one group.
pub const MAX_GROUP_FANS: usize = 100;

/// What the user may choose for `critical_coolant`. 60 °C counts as the most that such coolers endure (liquidctl uses it too), and the
/// coolant still rises a little after everything has gone to full speed. Above 50 °C something is wrong already.
pub const CRITICAL_COOLANT: RangeInclusive<f64> = 45.0..=55.0;
const USUAL_CRITICAL_COOLANT: f64 = 52.0;

/// Everything the user can change. A value missing from JSON takes its default. `ConfigRules::normalize` makes any config safe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NoCueConfig {
    pub version: u32,
    pub cooling: CoolingConfig,
    pub lighting: LightingConfig,
    /// For every pump screen that has no settings of its own.
    pub screen: ScreenConfig,
    /// By device id.
    pub screens: BTreeMap<String, ScreenConfig>,
    /// By device id. Also of devices that are not there at the moment.
    pub devices: BTreeMap<String, DeviceConfig>,
    pub general: GeneralConfig,
    /// In the order in which the user wants to see them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<FanGroup>,
    /// In the order in which they lie on top of each other.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scenes: Vec<Scene>,
    pub scene: Chosen,
}

impl NoCueConfig {
    pub fn screen_of(&self, device_id: &str) -> &ScreenConfig {
        self.screens.get(device_id).unwrap_or(&self.screen)
    }

    /// The group that this fan is in, by "deviceId/key".
    pub fn group_of(&self, fan: &str) -> Option<&FanGroup> {
        self.groups.iter().find(|group| group.fans.iter().any(|one| one == fan))
    }

    /// With the rules of all groups where `CoolingProfile::rule` finds them. Whoever asks for a rule needs these settings.
    pub fn with_group_rules(mut self) -> Self {
        for profile in &mut self.cooling.profiles {
            let ruled = self.groups.iter().filter_map(|group| Some((group, profile.groups.get(&group.id)?)));
            let of_groups = ruled.flat_map(|(group, rule)| group.fans.iter().map(|fan| (fan.clone(), rule.clone()))).collect();
            profile.of_groups = of_groups;
        }
        self
    }
}

impl Default for NoCueConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            cooling: CoolingConfig::default(),
            lighting: LightingConfig::default(),
            screen: ScreenConfig::default(),
            screens: BTreeMap::new(),
            devices: BTreeMap::new(),
            general: GeneralConfig::default(),
            groups: Vec::new(),
            scenes: Vec::new(),
            scene: Chosen::default(),
        }
    }
}

/// What the user has set for one device.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeviceConfig {
    /// The user's own name for it.
    pub name: Option<String>,
    /// The user's own names for its channels ("3") and zones ("fan3").
    pub parts: BTreeMap<String, String>,
    /// Whether noCUE may control this cooler. If the user has not said anything, only if somebody has seen it work with this model.
    pub control: Option<bool>,
    pub options: Options,
}

/// Fans that belong together, because they are mounted side by side or because the user wants them to run alike. No controller knows where its
/// fans are, so only the user can say.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FanGroup {
    pub id: String,
    /// For example "Radiator" or "Front".
    pub name: String,
    /// The device whose liquid they cool. `None` for fans in the case.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radiator_of: Option<String>,
    /// By "deviceId/key", as in `CoolingProfile::overrides`, and also of several controllers. In the order in which they are mounted, for the
    /// picture and for effects that run across all of them. No fan is in two groups.
    pub fans: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleKind {
    #[default]
    Fixed,
    Curve,
    /// A fan with fresh tachometer feedback. Never applies to a pump.
    Rpm,
}

pub const FAN_RPM: std::ops::RangeInclusive<u16> = 300..=6000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurvePoint {
    pub temperature: f64,
    /// Full speed unless given, so a point that lost its value on the way can never stop a fan.
    #[serde(default = "full")]
    pub percent: u8,
}

fn full() -> u8 {
    100
}

impl CurvePoint {
    pub const fn new(temperature: f64, percent: u8) -> Self {
        Self { temperature, percent }
    }
}

/// How one channel, or a group of them, picks its duty.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelRule {
    pub kind: RuleKind,
    pub fixed_percent: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_rpm: Option<u16>,
    pub sensor_id: String,
    pub points: Vec<CurvePoint>,
}

impl Default for ChannelRule {
    fn default() -> Self {
        Self { kind: RuleKind::Fixed, fixed_percent: 100, target_rpm: None, sensor_id: ids::COOLANT.into(), points: Vec::new() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CoolingProfile {
    pub id: String,
    pub name: String,
    pub built_in: bool,
    pub pump: ChannelRule,
    pub fans: ChannelRule,
    /// Rules for single channels, by "deviceId/key", and for all fans of one controller, by its id alone. A number alone means that channel of
    /// any controller: that is how it was when noCUE knew only one.
    #[serde(alias = "fanOverrides")]
    pub overrides: BTreeMap<String, ChannelRule>,
    /// Rules for groups of fans, by `FanGroup::id`. A fan with a rule of its own keeps that.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, ChannelRule>,
    /// The same by fan, "deviceId/key". Never written down: `NoCueConfig::with_group_rules` fills it, because a profile alone does not know which
    /// fans are in which group.
    #[serde(skip)]
    pub of_groups: BTreeMap<String, ChannelRule>,
}

impl CoolingProfile {
    /// The rule for one channel: the one that is closest to it.
    pub fn rule(&self, device_id: &str, channel: &CoolingChannel) -> &ChannelRule {
        let of = |key: &str| self.overrides.get(key);
        let key = channel_key(device_id, &channel.key);
        let own = of(&key);
        match channel.kind {
            // A pump follows nothing that was meant for fans.
            ChannelKind::Pump => own.unwrap_or(&self.pump),
            ChannelKind::Fan => own
                .or_else(|| self.of_groups.get(&key))
                .or_else(|| of(&channel.index.to_string()))
                .or_else(|| of(device_id))
                .unwrap_or(&self.fans),
        }
    }
}

/// How `overrides` calls a channel. `key` is `CoolingChannel::key`.
pub fn channel_key(device_id: &str, key: &str) -> String {
    format!("{device_id}/{key}")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CoolingConfig {
    pub active_profile_id: String,
    /// User profiles only. The built-in ones come from `ProfileCatalog` and cannot be edited.
    pub profiles: Vec<CoolingProfile>,
    /// At this coolant temperature everything runs at 100%, whatever the profile says.
    pub critical_coolant: f64,
}

impl Default for CoolingConfig {
    fn default() -> Self {
        Self { active_profile_id: "balanced".into(), profiles: Vec::new(), critical_coolant: USUAL_CRITICAL_COOLANT }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EffectKind {
    Off,
    #[default]
    Static,
    /// The colours lie side by side and stay where they are.
    Gradient,
    Breathing,
    /// Two beats and a rest.
    Heartbeat,
    /// Never more than three flashes a second, because faster ones can trigger seizures.
    Strobe,
    ColorCycle,
    /// Every part of a device, or every key, fades from one colour to another in its own time.
    RandomColors,
    /// Every part of a device has one colour, which it hands on to the next.
    Relay,
    RainbowWave,
    PastelRainbow,
    ColorWave,
    Spiral,
    /// Short blocks of light that move on, as above the entrance of a theatre.
    Marquee,
    Spinner,
    /// Bows that turn, and get longer and shorter.
    Arc,
    Visor,
    /// One light that runs through all parts of a device and back. Across a keyboard it bounces off the edges.
    PingPong,
    /// Around one fan, and around the next the other way.
    FigureEight,
    /// One colour after the other fills everything from one end.
    Wipe,
    /// From both sides until it is closed, and open again.
    Gate,
    /// Pieces that run in and pile up.
    Stack,
    Rain,
    Ripple,
    Watercolor,
    Nebula,
    Flicker,
    Storm,
    Temperature,
}

impl EffectKind {
    /// In the order in which a user should see them.
    pub const ALL: [Self; 29] = [
        Self::Static,
        Self::Gradient,
        Self::Breathing,
        Self::Heartbeat,
        Self::Strobe,
        Self::ColorCycle,
        Self::RandomColors,
        Self::Relay,
        Self::RainbowWave,
        Self::PastelRainbow,
        Self::ColorWave,
        Self::Spiral,
        Self::Marquee,
        Self::Spinner,
        Self::Arc,
        Self::Visor,
        Self::PingPong,
        Self::FigureEight,
        Self::Wipe,
        Self::Gate,
        Self::Stack,
        Self::Rain,
        Self::Ripple,
        Self::Watercolor,
        Self::Nebula,
        Self::Flicker,
        Self::Storm,
        Self::Temperature,
        Self::Off,
    ];

    /// As the user reads it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "Dark",
            Self::Static => "One colour",
            Self::Gradient => "Gradient",
            Self::Breathing => "Breathing",
            Self::Heartbeat => "Heartbeat",
            Self::Strobe => "Strobe",
            Self::ColorCycle => "Colour cycle",
            Self::RandomColors => "Random colours",
            Self::Relay => "Relay",
            Self::RainbowWave => "Rainbow",
            Self::PastelRainbow => "Pastel rainbow",
            Self::ColorWave => "Colour wave",
            Self::Spiral => "Spiral",
            Self::Marquee => "Theatre lights",
            Self::Spinner => "Spinner",
            Self::Arc => "Arcs",
            Self::Visor => "Scanner",
            Self::PingPong => "Ping pong",
            Self::FigureEight => "Figure eight",
            Self::Wipe => "Wipe",
            Self::Gate => "Gate",
            Self::Stack => "Stacking",
            Self::Rain => "Rain",
            Self::Ripple => "Ripples",
            Self::Watercolor => "Watercolour",
            Self::Nebula => "Nebula",
            Self::Flicker => "Flicker",
            Self::Storm => "Thunderstorm",
            Self::Temperature => "Temperature",
        }
    }

    /// How many colours the user should be able to choose for it. Any other number works too, but some of the colours have no use then.
    pub const fn colors(self) -> RangeInclusive<usize> {
        match self {
            Self::Off | Self::RainbowWave | Self::PastelRainbow => 0..=0,
            Self::Static => 1..=1,
            // The colour of the clouds, and that of the lightning.
            Self::Storm => 1..=2,
            Self::Gradient | Self::ColorCycle | Self::RandomColors | Self::Relay | Self::ColorWave | Self::Temperature => 2..=MAX_COLORS,
            _ => 1..=MAX_COLORS,
        }
    }

    pub const fn has_speed(self) -> bool {
        !matches!(self, Self::Off | Self::Static | Self::Gradient | Self::Temperature)
    }

    /// Whether `EffectSettings::reverse` makes a difference that can be seen.
    pub const fn has_direction(self) -> bool {
        !matches!(
            self,
            Self::Off
                | Self::Static
                | Self::Breathing
                | Self::Heartbeat
                | Self::Strobe
                | Self::RandomColors
                | Self::Ripple
                | Self::Watercolor
                | Self::Nebula
                | Self::Flicker
                | Self::Storm
                | Self::Temperature
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EffectSettings {
    pub kind: EffectKind,
    pub colors: Vec<Rgb>,
    /// 0 slowest, 100 fastest.
    pub speed: u8,
    pub reverse: bool,
    /// For `Temperature`: first colour at or below `low`, last colour at or above `high`.
    pub sensor_id: String,
    pub low: f64,
    pub high: f64,
}

impl EffectSettings {
    /// Colours and a speed that suit this effect, so that it looks good as soon as somebody picks it.
    pub fn usual(kind: EffectKind) -> Self {
        const RED: Rgb = Rgb::new(255, 20, 10);
        const AMBER: Rgb = Rgb::new(255, 140, 0);
        const GREEN: Rgb = Rgb::new(20, 220, 60);
        const CYAN: Rgb = Rgb::new(0, 210, 255);
        const BLUE: Rgb = Rgb::new(0, 90, 255);
        const VIOLET: Rgb = Rgb::new(140, 30, 255);
        const PINK: Rgb = Rgb::new(255, 30, 130);
        let colors: &[Rgb] = match kind {
            EffectKind::Off | EffectKind::RainbowWave | EffectKind::PastelRainbow => &[Rgb::WHITE],
            EffectKind::Static | EffectKind::Breathing => &[BLUE],
            EffectKind::Heartbeat | EffectKind::Visor => &[RED],
            EffectKind::Strobe => &[Rgb::WHITE],
            // All the colours there are, one after the other.
            EffectKind::ColorCycle | EffectKind::RandomColors | EffectKind::Relay | EffectKind::Spiral => {
                &[RED, AMBER, GREEN, CYAN, BLUE, VIOLET]
            }
            EffectKind::Gradient | EffectKind::ColorWave | EffectKind::Stack => &[BLUE, VIOLET, PINK],
            EffectKind::Marquee => &[AMBER],
            EffectKind::PingPong => &[CYAN],
            EffectKind::Spinner | EffectKind::Arc | EffectKind::FigureEight | EffectKind::Wipe | EffectKind::Gate => &[BLUE, PINK],
            EffectKind::Rain => &[BLUE, Rgb::WHITE],
            EffectKind::Ripple => &[CYAN, BLUE],
            EffectKind::Watercolor => {
                &[Rgb::new(255, 70, 130), Rgb::new(255, 160, 60), Rgb::new(60, 230, 140), Rgb::new(50, 150, 255), Rgb::new(160, 90, 255)]
            }
            EffectKind::Nebula => &[Rgb::new(30, 20, 255), Rgb::new(130, 0, 255), Rgb::new(255, 0, 130), Rgb::new(0, 130, 200)],
            EffectKind::Flicker => &[Rgb::new(255, 50, 0), Rgb::new(255, 120, 10)],
            EffectKind::Storm => &[Rgb::new(10, 40, 120), Rgb::new(220, 235, 255)],
            // Whatever else is chosen, blue is cold and red is hot.
            EffectKind::Temperature => &[BLUE, GREEN, RED],
        };
        Self { kind, colors: colors.to_vec(), ..Self::default() }
    }
}

impl Default for EffectSettings {
    fn default() -> Self {
        Self {
            kind: EffectKind::Static,
            colors: vec![Rgb::WHITE],
            speed: 50,
            reverse: false,
            sensor_id: ids::COOLANT.into(),
            low: 30.0,
            high: 50.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LightingConfig {
    pub enabled: bool,
    pub brightness: u8,
    pub effect: EffectSettings,
    /// "deviceId/zoneId" to an effect replacing `effect` for that zone only, or the id of a device alone for all of its zones that have none of
    /// their own.
    pub zone_overrides: BTreeMap<String, EffectSettings>,
}

impl Default for LightingConfig {
    fn default() -> Self {
        Self { enabled: true, brightness: 100, effect: EffectSettings::default(), zone_overrides: BTreeMap::new() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScreenFace {
    #[default]
    Gauge,
    Dual,
    Clock,
    Image,
    /// `ScreenConfig::design`.
    Design,
    /// `ScreenConfig::slides`, one after the other.
    Slides,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScreenConfig {
    pub enabled: bool,
    pub brightness: u8,
    /// 0, 90, 180 or 270, clockwise.
    pub rotation: u16,
    pub face: ScreenFace,
    pub primary_sensor_id: String,
    pub secondary_sensor_id: String,
    pub accent: Rgb,
    pub background: Rgb,
    pub text: Rgb,
    /// For `Image`: an item in the media library. `None` shows the plain background.
    pub media_id: Option<String>,
    /// For `Image`: how the picture lies on the screen.
    #[serde(skip_serializing_if = "is_usual")]
    pub framing: Framing,
    /// For `Image`: draw the primary sensor over the picture.
    pub show_reading: bool,
    /// For `Image`: what else is drawn over the picture, such as more readings in places of their own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overlay: Vec<Element>,
    pub clock_24_hour: bool,
    /// For `Design`.
    #[serde(skip_serializing_if = "is_usual")]
    pub design: Design,
    /// For `Slides`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub slides: Vec<Slide>,
}

/// One entry in a list that the screen goes through again and again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Slide {
    /// How long it stays.
    pub seconds: u32,
    /// What it shows. Its brightness, its rotation, whether it is enabled and a list of its own do not count.
    pub screen: ScreenConfig,
}

impl Default for Slide {
    fn default() -> Self {
        Self { seconds: 30, screen: ScreenConfig::default() }
    }
}

/// In one list.
pub const MAX_SLIDES: usize = 20;
/// How long one of them can stay, in seconds.
pub const SLIDE_SECONDS: RangeInclusive<u32> = 1..=86_400;

impl ScreenConfig {
    /// What is on the screen at this moment, by `ScreenInput::time`: these settings, or those of one slide. And how much longer.
    pub fn on_show(&self, time: Duration) -> (&ScreenConfig, Duration) {
        let long = |slide: &Slide| u64::from(slide.seconds.clamp(*SLIDE_SECONDS.start(), *SLIDE_SECONDS.end()));
        let round: u64 = self.slides.iter().map(long).sum();
        if self.face != ScreenFace::Slides || round == 0 {
            return (self, Duration::MAX);
        }
        let mut at = Duration::new(time.as_secs() % round, time.subsec_nanos());
        for slide in &self.slides {
            let whole = Duration::from_secs(long(slide));
            if at < whole {
                return (&slide.screen, whole - at);
            }
            at -= whole;
        }
        (self, Duration::MAX)
    }

    /// The picture that is needed at this moment, an item in the media library, and how it lies on the screen. `ScreenInput::media` has to be
    /// this one, or nothing for as long as it is being loaded. Ask for a moment later as well, to have the next one ready in time.
    pub fn picture(&self, time: Duration) -> Option<(&str, Framing)> {
        let shown = self.on_show(time).0;
        let (id, framing) = match shown.face {
            ScreenFace::Image => (&shown.media_id, shown.framing),
            ScreenFace::Design => (&shown.design.background.media_id, shown.design.background.framing),
            _ => return None,
        };
        Some((id.as_deref()?, framing))
    }

    /// The parts that can come out of a file from somebody else: framings, overlays, designs and lists. Safe to use whatever they were before.
    pub fn with_safe_designs(mut self) -> Self {
        self.framing = self.framing.within_limits();
        self.overlay = Element::all_within_limits(self.overlay);
        self.design = self.design.within_limits();
        self.slides.retain(|slide| slide.screen.face != ScreenFace::Slides);
        self.slides.truncate(MAX_SLIDES);
        let safe = |slide: Slide| Slide {
            seconds: slide.seconds.clamp(*SLIDE_SECONDS.start(), *SLIDE_SECONDS.end()),
            screen: ScreenConfig { slides: Vec::new(), ..slide.screen }.with_safe_designs(),
        };
        self.slides = self.slides.into_iter().map(safe).collect();
        self
    }
}

impl Default for ScreenConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            brightness: 80,
            rotation: 0,
            face: ScreenFace::Gauge,
            primary_sensor_id: ids::COOLANT.into(),
            secondary_sensor_id: ids::CPU_TEMPERATURE.into(),
            accent: Rgb::new(0x4C, 0xC2, 0xFF),
            background: Rgb::BLACK,
            text: Rgb::WHITE,
            media_id: None,
            framing: Framing::default(),
            show_reading: false,
            overlay: Vec::new(),
            clock_24_hour: true,
            design: Design::default(),
            slides: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GeneralConfig {
    pub fahrenheit: bool,
}

pub trait ConfigRules: Send + Sync {
    /// Safe to run whatever was passed in: values clamped, curves sorted and never falling, ids unique, no NaN.
    fn normalize(&self, config: NoCueConfig) -> NoCueConfig;
    fn to_json(&self, config: &NoCueConfig) -> String;

    /// Reads as much as is usable and normalises it. An error, written for the user, when the text cannot be used at all or
    /// comes from a newer version.
    fn parse(&self, json: &str) -> Result<NoCueConfig, String>;
}
