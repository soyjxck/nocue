// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::Path;

use nocue_core::{
    color::Rgb,
    config::{
        ChannelRule, CoolingConfig, CoolingProfile, CurvePoint, EffectKind, EffectSettings, FanGroup, LightingConfig, NoCueConfig,
        RuleKind, ScreenConfig, ScreenFace, channel_key,
    },
    import::{IcueImage, IcueImport, IcueImporter},
    scene::{Cue, Scene},
    sensor::ids,
};

use super::service::COOLER;

/// The profile somebody made for themselves.
pub const OWN_PROFILE: &str = "user-1";

/// Drawn for this demo, so the library has something in it without shipping anybody's artwork.
pub const PICTURES: [(&str, &[u8], usize); 3] = [
    ("Sunset.png", include_bytes!("../../assets/demo/Sunset.png"), 1),
    ("Rings.gif", include_bytes!("../../assets/demo/Rings.gif"), 12),
    ("Hills.jpg", include_bytes!("../../assets/demo/Hills.jpg"), 1),
];

fn fixed(percent: u8) -> ChannelRule {
    ChannelRule { kind: RuleKind::Fixed, fixed_percent: percent, ..Default::default() }
}

pub fn curve(sensor: &str, points: &[(f64, u8)]) -> ChannelRule {
    let points = points.iter().map(|(temperature, percent)| CurvePoint::new(*temperature, *percent)).collect();
    ChannelRule { kind: RuleKind::Curve, sensor_id: sensor.into(), points, ..Default::default() }
}

/// Settings of someone who has used noCUE for a week.
pub fn config() -> NoCueConfig {
    let late_night = CoolingProfile {
        id: OWN_PROFILE.into(),
        name: "Late night".into(),
        built_in: false,
        pump: fixed(55),
        fans: curve(ids::COOLANT, &[(30.0, 15), (35.0, 24), (40.0, 38), (46.0, 70), (52.0, 100)]),
        // As it was written when noCUE knew only one controller.
        overrides: [("3".into(), curve(ids::GPU_TEMPERATURE, &[(40.0, 20), (60.0, 45), (75.0, 80), (85.0, 100)]))].into(),
        ..Default::default()
    };
    // Three on the radiator, and three in the case.
    let group = |id: &str, name: &str, radiator_of: Option<&str>, fans: [u8; 3]| FanGroup {
        id: id.into(),
        name: name.into(),
        radiator_of: radiator_of.map(Into::into),
        fans: fans.map(|fan| channel_key(COOLER, &fan.to_string())).into(),
    };
    NoCueConfig {
        cooling: CoolingConfig { profiles: vec![late_night], ..Default::default() },
        lighting: LightingConfig { brightness: 80, effect: wave(), ..Default::default() },
        groups: vec![group("group-1", "Radiator", Some(COOLER), [1, 2, 3]), group("group-2", "Case fans", None, [4, 5, 6])],
        ..Default::default()
    }
}

/// From blue to pink.
fn wave() -> EffectSettings {
    EffectSettings {
        kind: EffectKind::ColorWave,
        colors: vec![Rgb::new(0, 0x78, 0xFF), Rgb::new(0x9B, 0x2C, 0xFF), Rgb::new(0xFF, 0x2D, 0x87)],
        speed: 40,
        ..Default::default()
    }
}

/// All of it white, as many people have it.
pub fn white() -> LightingConfig {
    LightingConfig {
        brightness: 80,
        effect: EffectSettings { colors: vec![Rgb::WHITE], ..EffectSettings::usual(EffectKind::Static) },
        ..Default::default()
    }
}

pub struct DemoImporter;

impl IcueImporter for DemoImporter {
    fn read(&self, _folder: &Path) -> IcueImport {
        let profile = |name: &str, pump, points| CoolingProfile {
            id: name.into(),
            name: name.into(),
            pump: fixed(pump),
            fans: curve(ids::COOLANT, points),
            ..Default::default()
        };
        // Only names: there is no such folder.
        let image = |name: &str, bytes| IcueImage { name: name.into(), path: name.into(), bytes };
        IcueImport {
            profiles: vec![
                profile("Silent gaming", 60, &[(30.0, 25), (40.0, 45), (50.0, 100)]),
                profile("Render box", 100, &[(28.0, 50), (45.0, 100)]),
            ],
            images: vec![image("aurora.gif", 4_812_000), image("sunset.png", 212_000)],
            notes: vec![
                "The \"Quiet\", \"Balanced\" and \"Extreme\" curves are built into iCUE, so they were left out.".into(),
                "Lighting can't be brought over.".into(),
            ],
        }
    }
}

/// One for the night that comes by itself, one for games, and one that only the user chooses.
pub fn scenes() -> Vec<Scene> {
    let lights = |kind, colors: &[Rgb], brightness| LightingConfig {
        effect: EffectSettings { colors: colors.to_vec(), ..EffectSettings::usual(kind) },
        brightness,
        ..Default::default()
    };
    let amber = Rgb::new(0xFF, 0x7A, 0x1F);
    vec![
        Scene {
            id: "night".into(),
            name: "Night".into(),
            profile_id: Some("quiet".into()),
            lighting: Some(lights(EffectKind::Static, &[amber], 35)),
            screen: Some(ScreenConfig { face: ScreenFace::Clock, brightness: 20, accent: amber, ..Default::default() }),
            cues: vec![Cue::Daily { from: 22 * 60, until: 7 * 60 }],
            ..Default::default()
        },
        Scene {
            id: "game".into(),
            name: "Game".into(),
            profile_id: Some("performance".into()),
            cues: vec![Cue::Front("game.exe".into()), Cue::Daily { from: 20 * 60, until: 22 * 60 + 30 }],
            ..Default::default()
        },
        Scene {
            id: "film".into(),
            name: "Film".into(),
            lighting: Some(LightingConfig { enabled: false, ..Default::default() }),
            ..Default::default()
        },
    ]
}
