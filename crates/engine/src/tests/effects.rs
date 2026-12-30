// SPDX-License-Identifier: GPL-3.0-or-later
//! What holds for every effect. What is special about one of them is in effects_each.rs.
use std::{f64::consts::TAU, time::Duration};

use nocue_core::{
    color::Rgb,
    config::{ConfigRules, EffectKind, EffectSettings, LightingConfig, MAX_COLORS, NoCueConfig},
    device::{LedShape, LedZone, Place},
    lighting::LightingEngine,
    sensor::SensorSnapshot,
};

use super::{Any, NOTHING, coolant};
use crate::{
    Effects, Rules,
    blend::{dim, mix},
    effects::{passing, seconds as round, wrap},
};

pub const RED: Rgb = Rgb::new(255, 0, 0);
pub const GREEN: Rgb = Rgb::new(0, 255, 0);
pub const BLUE: Rgb = Rgb::new(0, 0, 255);

const KINDS: [EffectKind; EffectKind::ALL.len()] = EffectKind::ALL;

pub fn zone(id: String, shape: LedShape, offset: usize, count: usize) -> LedZone {
    LedZone { name: id.clone(), id, shape, offset, count, places: Vec::new() }
}

/// A pump ring of 24 LEDs and six fans of 8.
pub fn cooler() -> Vec<LedZone> {
    let fans = (1..=6).map(|i| zone(format!("fan{i}"), LedShape::Ring, 16 + 8 * i, 8));
    std::iter::once(zone("pump".into(), LedShape::Ring, 0, 24)).chain(fans).collect()
}

/// Memory modules of 10 LEDs.
pub fn memory(modules: usize) -> Vec<LedZone> {
    (0..modules).map(|i| zone(format!("dimm{}", i + 1), LedShape::Strip, i * 10, 10)).collect()
}

/// A field with keys of these widths side by side, one row below the other. Everything in hundredths of a key.
pub fn field(offset: usize, rows: &[&[u16]]) -> LedZone {
    let mut places = Vec::new();
    for (row, y) in rows.iter().zip((0..).step_by(100)) {
        let mut x = 0;
        for &width in *row {
            places.push(Place { x, y, width, height: 100 });
            x += width;
        }
    }
    LedZone { places: places.clone(), ..zone("keys".into(), LedShape::Field, offset, places.len()) }
}

/// The letters of a keyboard with everything around them, a space bar, and a logo of three LEDs that are seen as one.
pub fn keyboard() -> Vec<LedZone> {
    let one = [100_u16; 13];
    let row = |first: u16, count: usize, last: u16| [&[first][..], &one[..count], &[last]].concat();
    let rows = [row(100, 12, 200), row(150, 12, 150), row(175, 11, 225), row(225, 10, 275), vec![125, 125, 125, 625, 125, 125, 125, 125]];
    let keys = field(0, &rows.each_ref().map(Vec::as_slice));
    let logo = zone("logo".into(), LedShape::Dot, keys.count, 3);
    vec![keys, logo]
}

pub fn effect(kind: EffectKind, colors: &[Rgb]) -> EffectSettings {
    EffectSettings { kind, colors: colors.to_vec(), ..Default::default() }
}

pub fn all(effect: EffectSettings) -> LightingConfig {
    LightingConfig { effect, ..Default::default() }
}

fn seconds(seconds: f64) -> Duration {
    Duration::from_secs_f64(seconds)
}

fn frame_on(device: &str, config: &LightingConfig, zones: &[LedZone], sensors: &SensorSnapshot, time: Duration) -> Vec<Rgb> {
    let mut frame = vec![Rgb::new(1, 2, 3); zones.iter().map(|zone| zone.offset + zone.count).max().unwrap_or(0)];
    Effects.render(config, device, zones, sensors, time, &mut frame);
    frame
}

pub fn frame(config: &LightingConfig, zones: &[LedZone], time: f64) -> Vec<Rgb> {
    frame_on("dev", config, zones, &SensorSnapshot::default(), seconds(time))
}

pub fn distance(a: Rgb, b: Rgb) -> u8 {
    a.r.abs_diff(b.r).max(a.g.abs_diff(b.g)).max(a.b.abs_diff(b.b))
}

#[test]
fn every_effect_draws_with_the_colours_it_was_given() {
    for kind in KINDS {
        for zones in [cooler(), memory(4), keyboard()] {
            let config = all(effect(kind, &[RED]));
            let leds: Vec<_> = (0..300).flat_map(|i| frame(&config, &zones, f64::from(i) / 20.0)).collect();
            let brightest = leds.iter().map(|c| c.r.max(c.g).max(c.b)).max().unwrap();
            assert!(if kind == EffectKind::Off { brightest == 0 } else { brightest > 60 }, "{kind:?}: {brightest}");
            // With one colour, only these bring in others: the whole colour wheel, white stars and white lightning.
            let others = matches!(
                kind,
                EffectKind::RainbowWave
                    | EffectKind::PastelRainbow
                    | EffectKind::ColorCycle
                    | EffectKind::RandomColors
                    | EffectKind::Nebula
                    | EffectKind::Storm
            );
            assert!(others || leds.iter().all(|c| (c.g, c.b) == (0, 0)), "{kind:?}");
        }
    }
}

#[test]
fn the_same_time_gives_the_same_picture_on_every_device() {
    for kind in KINDS {
        let config = all(effect(kind, &[RED, BLUE]));
        for i in 0..25 {
            for zones in [cooler(), keyboard()] {
                let [one, two] = ["one", "two"]
                    .map(|device| frame_on(device, &config, &zones, &SensorSnapshot::default(), seconds(f64::from(i) * 0.37)));
                assert_eq!(one, two, "{kind:?}");
            }
        }
    }
}

#[test]
fn rings_of_different_sizes_line_up() {
    for kind in [
        EffectKind::Gradient,
        EffectKind::RainbowWave,
        EffectKind::PastelRainbow,
        EffectKind::ColorWave,
        EffectKind::Spiral,
        EffectKind::Spinner,
        EffectKind::Visor,
    ] {
        let config = all(effect(kind, &[RED, GREEN, BLUE]));
        for i in 0..25 {
            let frame = frame(&config, &cooler(), f64::from(i) * 0.37);
            // The front edge of a spinner is one LED wide, and so differs between the two sizes. Everything behind it is the same.
            if kind != EffectKind::Spinner {
                assert!((0..8).all(|led| frame[led * 3] == frame[24 + led]), "{kind:?}: {frame:?}");
            }
            assert_eq!(frame[24..32], frame[32..40], "{kind:?}");
        }
    }
}

#[test]
fn waves_and_spinners_move_towards_higher_leds_or_the_other_way_in_reverse() {
    // How far the brightest LED moves in a quarter of a round, one LED at a time.
    let travel = |kind, reverse| {
        let effect = EffectSettings { reverse, ..effect(kind, &[RED]) };
        let round = round(&effect);
        let config = all(effect);
        let brightest = |time: f64| {
            let ring = frame(&config, &cooler(), time);
            (0..24).max_by_key(|&led| (ring[led].r, 24 - led)).unwrap() as i32
        };
        let (mut last, mut moved) = (brightest(0.0), 0);
        for i in 0..=(round / 4.0 * 100.0) as u32 {
            let now = brightest(f64::from(i) / 100.0);
            moved += (now - last + 36) % 24 - 12;
            last = now;
        }
        moved
    };
    for kind in [EffectKind::Spinner, EffectKind::ColorWave] {
        assert!((5..=8).contains(&travel(kind, false)), "{kind:?}");
        assert!((-8..=-5).contains(&travel(kind, true)), "{kind:?}");
    }
}

#[test]
fn colours_do_not_go_dark_or_grey_halfway() {
    let yellow = Rgb::new(255, 220, 0);
    let (magenta, cyan) = (Rgb::new(255, 0, 255), Rgb::new(0, 255, 255));
    let (orange, violet) = (Rgb::new(255, 100, 0), Rgb::new(128, 0, 255));
    for (a, b) in [(RED, GREEN), (RED, BLUE), (BLUE, yellow), (cyan, magenta), (orange, BLUE), (GREEN, violet), (RED, cyan)] {
        assert_eq!((mix(a, b, 0.0), mix(a, b, 1.0)), (a, b));
        let middle = mix(a, b, 0.5);
        let (high, low) = (middle.r.max(middle.g).max(middle.b), middle.r.min(middle.g).min(middle.b));
        assert!(high >= 170, "{a} to {b} is dark in the middle: {middle}");
        // Red and cyan are exact opposites: only white lies between them, and no choice of colour would be right.
        assert!(b == cyan || high - low >= 60, "{a} to {b} is grey in the middle: {middle}");
    }
    // White that belongs to one of the colours is not taken away.
    assert!((120..=200).contains(&mix(Rgb::WHITE, BLUE, 0.5).r));
    assert_eq!(mix(Rgb::WHITE, Rgb::WHITE, 0.5), Rgb::WHITE);
    assert_eq!(mix(Rgb::BLACK, Rgb::BLACK, 0.5), Rgb::BLACK);
    // A fade to black is even.
    assert_eq!(mix(Rgb::new(255, 128, 0), Rgb::BLACK, 0.5), Rgb::new(128, 64, 0));
    assert_eq!(mix(RED, BLUE, f64::NAN), Rgb::BLACK);
}

#[test]
fn mixing_is_smooth_for_any_two_colours() {
    let mut any = Any(3);
    for _ in 0..300 {
        let (a, b) = (any.color(), any.color());
        let steps: Vec<_> = (0..=1000).map(|t| mix(a, b, f64::from(t) / 1000.0)).collect();
        assert!(steps.windows(2).all(|pair| distance(pair[0], pair[1]) <= 12), "{a} to {b}");
    }
}

#[test]
fn the_cheaper_forms_give_the_same_values() {
    for i in 0..=100_000 {
        let place = f64::from(i) / 100_000.0;
        assert!((passing(place) - (1.0 - 2.0 * place).acos() / TAU).abs() < 2e-6, "{place}");
    }
    for value in 0..=255 {
        for percent in 0..=100_u8 {
            let (color, level) = (Rgb::new(value, 255 - value, 7), f64::from(percent) / 100.0);
            assert_eq!(dim(color, level), color.scale(level), "{color} at {percent}%");
        }
    }
}

#[test]
fn brightness_is_applied_last() {
    for kind in KINDS {
        let full = all(effect(kind, &[RED, Rgb::new(20, 200, 90), Rgb::WHITE]));
        let some = LightingConfig { brightness: 35, ..full.clone() };
        let too_much = LightingConfig { brightness: 200, ..full.clone() };
        for zones in [cooler(), memory(4), keyboard()] {
            for i in 0..12 {
                let time = f64::from(i) * 0.41;
                let expected: Vec<_> = frame(&full, &zones, time).into_iter().map(|color| color.scale(0.35)).collect();
                assert_eq!(frame(&some, &zones, time), expected, "{kind:?}");
                assert_eq!(frame(&too_much, &zones, time), frame(&full, &zones, time), "{kind:?}");
            }
        }
    }
}

#[test]
fn a_zone_of_its_own_wins_over_the_general_effect() {
    let own = |color| effect(EffectKind::Static, &[color]);
    let config = LightingConfig {
        zone_overrides: [
            ("dev/fan2".into(), own(GREEN)),
            ("dev/fan22".into(), own(BLUE)),
            ("dev2/fan3".into(), own(BLUE)),
            ("de/fan3".into(), own(BLUE)),
            ("other/fan3".into(), own(BLUE)),
            ("fan5".into(), own(BLUE)),
            // For a whole device, but not for this one.
            ("dev2".into(), own(BLUE)),
            ("de".into(), own(BLUE)),
        ]
        .into(),
        ..all(own(RED))
    };
    let expected: Vec<_> = (0..72).map(|led| if (32..40).contains(&led) { GREEN } else { RED }).collect();
    assert_eq!(frame(&config, &cooler(), 0.0), expected);
    // The id of a device alone is for all of its zones that have none of their own.
    let mut config = config;
    config.zone_overrides.insert("dev".into(), own(Rgb::WHITE));
    let expected: Vec<_> = (0..72).map(|led| if (32..40).contains(&led) { GREEN } else { Rgb::WHITE }).collect();
    assert_eq!(frame(&config, &cooler(), 0.0), expected);
    assert_eq!(frame_on("dev3", &config, &cooler(), &SensorSnapshot::default(), Duration::ZERO), [RED; 72]);
    // The beginning of an id is another id.
    let zones = [("fan22", 0), ("fan2", 8), ("fan", 16)].map(|(id, offset)| zone(id.into(), LedShape::Ring, offset, 8));
    assert_eq!(frame(&config, &zones, 0.0), [[BLUE; 8], [GREEN; 8], [Rgb::WHITE; 8]].concat());
    // Ids far longer than any real one, and with slashes of their own.
    let name = "x/".repeat(200);
    let zones = [zone(name.clone(), LedShape::Strip, 0, 3)];
    let config = LightingConfig { zone_overrides: [(format!("{name}/{name}"), own(BLUE))].into(), ..Default::default() };
    assert_eq!(frame_on(&name, &config, &zones, &SensorSnapshot::default(), Duration::ZERO), [BLUE; 3]);
}

#[test]
fn temperature_goes_from_the_first_colour_to_the_last() {
    let config = all(EffectSettings { low: 30.0, high: 50.0, ..effect(EffectKind::Temperature, &[BLUE, GREEN, RED]) });
    for (temperature, expected) in [(20.0, BLUE), (30.0, BLUE), (40.0, GREEN), (50.0, RED), (99.0, RED), (f64::INFINITY, RED)] {
        let sensors = coolant(temperature).snapshot(Duration::ZERO);
        assert_eq!(frame_on("dev", &config, &cooler(), &sensors, seconds(3.0)), [expected; 72], "{temperature}");
    }
}

#[test]
fn temperature_without_a_reading_shows_the_first_colour_dimmed() {
    let config = all(effect(EffectKind::Temperature, &[BLUE, RED]));
    for readings in [NOTHING, coolant(f64::NAN)] {
        let sensors = readings.snapshot(Duration::ZERO);
        assert_eq!(frame_on("dev", &config, &memory(4), &sensors, seconds(3.0)), [Rgb::new(0, 0, 64); 40]);
    }
}

#[test]
fn still_means_that_time_changes_nothing() {
    for kind in KINDS {
        let config = all(effect(kind, &[RED, BLUE]));
        let frames: Vec<_> = (0..100).map(|i| frame(&config, &cooler(), f64::from(i) * 0.13)).collect();
        let still = Effects.is_still(&config, "dev", &cooler());
        assert_eq!(still, !kind.has_speed(), "{kind:?}");
        assert_eq!(still, frames.iter().all(|frame| *frame == frames[0]), "{kind:?}");
        assert!(Effects.is_still(&LightingConfig { enabled: false, ..config.clone() }, "dev", &cooler()));
        assert!(Effects.is_still(&LightingConfig { brightness: 0, ..config.clone() }, "dev", &cooler()));
        assert!(Effects.is_still(&config, "dev", &[]));
        assert!(Effects.is_still(&config, "dev", &[zone("none".into(), LedShape::Ring, 0, 0)]));
    }
    let one = LightingConfig { zone_overrides: [("dev/fan6".into(), effect(EffectKind::Rain, &[RED]))].into(), ..Default::default() };
    assert!(!Effects.is_still(&one, "dev", &cooler()));
    assert!(Effects.is_still(&one, "elsewhere", &cooler()));
}

/// A port with nothing on it is a zone as well.
#[test]
fn a_zone_without_lights_does_not_count() {
    let fan = |id: &str, offset| zone(id.into(), LedShape::Ring, offset, 8);
    let (all_lit, one_dark) = (vec![fan("a", 0), fan("b", 8)], vec![fan("a", 0), zone("none".into(), LedShape::Ring, 8, 0), fan("b", 8)]);
    for kind in KINDS {
        let config = all(effect(kind, &[RED, BLUE]));
        for i in 0..20 {
            let time = f64::from(i) * 0.37;
            assert_eq!(frame(&config, &all_lit, time), frame(&config, &one_dark, time), "{kind:?}");
        }
    }
}

/// Exactly 1 would be a whole round further than 0.
#[test]
fn a_part_of_a_round_is_never_a_whole_one() {
    assert_eq!([-1e-17, -0.25, 0.0, 0.999, 1.0, 1.5].map(wrap), [0.0, 0.75, 0.0, 0.999, 0.0, 0.5]);
}

#[test]
fn switched_off_means_black() {
    let off = [LightingConfig { enabled: false, ..Default::default() }, LightingConfig { brightness: 0, ..Default::default() }];
    for config in off {
        assert_eq!(frame(&config, &cooler(), 0.0), [Rgb::BLACK; 72]);
    }
}

#[test]
fn nonsense_never_panics_and_never_paints_outside_a_zone() {
    let mut any = Any(11);
    for _ in 0..4000 {
        let config = any.config().lighting;
        let zones: Vec<_> = (0..any.below(4))
            .map(|i| LedZone {
                id: format!("z{i}"),
                name: String::new(),
                shape: any.one(&[LedShape::Ring, LedShape::Strip, LedShape::Dot, LedShape::Field]),
                offset: if any.chance(0.05) { usize::MAX } else { any.below(40) },
                count: if any.chance(0.05) { usize::MAX } else { any.below(30) },
                // Too few, too many, on top of each other, of no size at all, and as far out as a number goes.
                places: any.many(20, |any| {
                    let size = any.one(&[0, 1, 100, u16::MAX]);
                    let mut one = || if any.chance(0.3) { size } else { any.below(2000) as u16 };
                    Place { x: one(), y: one(), width: one(), height: one() }
                }),
            })
            .collect();
        let mut frame = vec![Rgb::WHITE; any.below(40)];
        let sensors = coolant(any.temperature()).cpu(any.temperature()).snapshot(Duration::ZERO);
        let time = match any.below(10) {
            0 => Duration::MAX,
            1 => Duration::from_nanos(any.next()),
            _ => Duration::from_secs(any.next()),
        };
        Effects.render(&config, "dev", &zones, &sensors, time, &mut frame);
        for (led, color) in frame.iter().enumerate() {
            let inside = zones.iter().any(|zone| led >= zone.offset && led - zone.offset < zone.count);
            assert!(inside || *color == Rgb::BLACK, "LED {led} is {color} with {zones:?}");
        }
        Effects.is_still(&config, "dev", &zones);
    }
}

#[test]
fn drawing_allocates_nothing() {
    let own = effect(EffectKind::Visor, &[RED, BLUE]);
    let configs = KINDS.map(|kind| LightingConfig {
        brightness: 70,
        zone_overrides: [("dev/fan2".into(), own.clone()), ("dev/dimm1".into(), own.clone())].into(),
        ..all(effect(kind, &[RED, GREEN, BLUE]))
    });
    let (cooler, memory, keyboard, sensors) = (cooler(), memory(2), keyboard(), coolant(40.0).snapshot(Duration::ZERO));
    let mut frame = [Rgb::BLACK; 72];
    let counted = allocation_counter::measure(|| {
        for config in &configs {
            for i in 0..50 {
                Effects.render(config, "dev", &cooler, &sensors, Duration::from_millis(i * 33), &mut frame);
                Effects.render(config, "dev", &memory, &sensors, Duration::from_millis(i * 33), &mut frame[..20]);
                Effects.render(config, "dev", &keyboard, &sensors, Duration::from_millis(i * 33), &mut frame);
                Effects.is_still(config, "dev", &cooler);
            }
        }
    });
    assert_eq!(counted.count_total, 0);
    // Proof that the counter counts.
    assert!(allocation_counter::measure(|| drop(std::hint::black_box(vec![1_u8; 100]))).count_total > 0);
}

/// Watches an effect in very small steps of time: at a high and a low speed, where all its rounds begin again, and after more than a year
/// of running.
fn nothing_ever_jumps(kind: EffectKind) {
    const WHITE: Rgb = Rgb::WHITE;
    const MOST: usize = 72;
    let sets: [&[Rgb]; 3] = [&[RED], &[RED, BLUE], &[WHITE, GREEN, RED, BLUE, WHITE]];
    let mut frames = [[Rgb::BLACK; MOST]; 4];
    // A keyboard takes longer to draw, so it is watched for a shorter time.
    let devices = [(cooler(), 800, &sets[..]), (memory(4), 800, &sets[..]), (keyboard(), 300, &sets[1..2])];
    for (zones, steps, sets) in &devices {
        for colors in *sets {
            for (speed, step) in [(100, 0.003), (35, 0.012)] {
                let effect = EffectSettings { speed, reverse: speed < 100, ..effect(kind, colors) };
                let several = colors.len() as f64;
                // After this time every one of them is back where it was, except for those that never are.
                let all_rounds = round(&effect) * several * 6.0;
                let config = all(effect);
                for start in [0.0, all_rounds * 10.0 - 1.0, 400.123 * 86_400.0] {
                    let draw = |time: f64, frame: &mut [Rgb]| {
                        Effects.render(&config, "d", zones, &SensorSnapshot::default(), seconds(start + time), frame);
                    };
                    for i in 0..*steps {
                        draw(i as f64 * step, &mut frames[i % 4]);
                        if i < 3 {
                            continue;
                        }
                        let [a, b, c, d] = [1, 2, 3, 4].map(|n| frames[(i + n) % 4]);
                        for led in (0..MOST).filter(|&led| is_sudden(a[led], b[led], c[led], d[led])) {
                            // Looked at sixteen times more closely, a quick movement falls apart into small steps. A jump stays a jump.
                            let closer: Vec<_> = (0..=16)
                                .map(|n| {
                                    let mut frame = [Rgb::BLACK; MOST];
                                    draw((i as f64 - 2.0 + f64::from(n) / 16.0) * step, &mut frame);
                                    frame[led]
                                })
                                .collect();
                            let largest = closer.windows(2).map(|pair| distance(pair[0], pair[1])).max().unwrap();
                            assert!(
                                largest <= distance(b[led], c[led]) / 3,
                                "LED {led} of {} jumps from {} to {} {:.3} s after {start}, speed {speed}, {several} colours",
                                zones[0].id,
                                b[led],
                                c[led],
                                (i as f64 - 2.0) * step
                            );
                        }
                    }
                }
            }
        }
    }
}

/// A step much larger than the ones around it. Mostly a jump, but it can be a quick movement that something brighter hides in part.
fn is_sudden(a: Rgb, b: Rgb, c: Rgb, d: Rgb) -> bool {
    u16::from(distance(b, c)) > 8 + 2 * u16::from(distance(a, b).max(distance(c, d)))
}

#[test]
fn the_check_for_jumps_notices_a_sudden_step_but_not_a_quick_movement() {
    let steps = |all: [u8; 4]| all.map(|v| Rgb::new(v, v, v));
    for (all, sudden) in [([50, 50, 59, 59], true), ([200, 198, 20, 18], true), ([0, 0, 25, 55], false), ([0, 40, 80, 75], false)] {
        let [a, b, c, d] = steps(all);
        assert_eq!(is_sudden(a, b, c, d), sudden, "{all:?}");
    }
}

macro_rules! moving {
    ($($name:ident: $kind:ident),*) => {$(
        mod $name {
            #[test]
            fn is_smooth() {
                super::nothing_ever_jumps(super::EffectKind::$kind);
            }

            #[test]
            fn does_not_flash_too_often() {
                super::no_light_flashes_more_than_three_times_a_second(super::EffectKind::$kind);
            }
        }
    )*};
}

moving!(
    breathing: Breathing,
    heartbeat: Heartbeat,
    strobe: Strobe,
    color_cycle: ColorCycle,
    random_colors: RandomColors,
    relay: Relay,
    rainbow_wave: RainbowWave,
    pastel_rainbow: PastelRainbow,
    color_wave: ColorWave,
    spiral: Spiral,
    marquee: Marquee,
    spinner: Spinner,
    arc: Arc,
    visor: Visor,
    ping_pong: PingPong,
    figure_eight: FigureEight,
    wipe: Wipe,
    gate: Gate,
    stack: Stack,
    rain: Rain,
    ripple: Ripple,
    watercolor: Watercolor,
    nebula: Nebula,
    flicker: Flicker,
    storm: Storm
);

/// So that nobody forgets the lines above for a new one.
#[test]
fn every_effect_that_moves_is_watched() {
    let watched: Vec<_> = include_str!("effects.rs").lines().map(|line| line.trim().trim_end_matches(',')).collect();
    for kind in KINDS.into_iter().filter(|kind| kind.has_speed()) {
        assert!(watched.iter().any(|line| line.ends_with(&format!(": {kind:?}"))), "{kind:?}");
    }
}

// What the app tells the user about them

#[test]
fn every_effect_has_a_name_of_its_own_and_is_there_once() {
    for (i, kind) in KINDS.into_iter().enumerate() {
        for other in &KINDS[i + 1..] {
            assert!(kind != *other && kind.name() != other.name(), "{kind:?} and {other:?}");
        }
        let name = kind.name();
        assert!(name.len() <= 20 && name.starts_with(|c: char| c.is_ascii_uppercase()) && !name.contains("olor"), "{name}");
        // A match that names them all, so a new one cannot be left out of the list without a word.
        let next = match kind {
            EffectKind::Off
            | EffectKind::Static
            | EffectKind::Gradient
            | EffectKind::Breathing
            | EffectKind::Heartbeat
            | EffectKind::Strobe
            | EffectKind::ColorCycle
            | EffectKind::RandomColors
            | EffectKind::Relay
            | EffectKind::RainbowWave
            | EffectKind::PastelRainbow
            | EffectKind::ColorWave
            | EffectKind::Spiral
            | EffectKind::Marquee
            | EffectKind::Spinner
            | EffectKind::Arc
            | EffectKind::Visor
            | EffectKind::PingPong
            | EffectKind::FigureEight
            | EffectKind::Wipe
            | EffectKind::Gate
            | EffectKind::Stack
            | EffectKind::Rain
            | EffectKind::Ripple
            | EffectKind::Watercolor
            | EffectKind::Nebula
            | EffectKind::Flicker
            | EffectKind::Storm
            | EffectKind::Temperature => 1,
        };
        assert_eq!(next, 1);
    }
}

/// Half a minute on all three devices, one frame after the other.
fn film(effect: &EffectSettings) -> Vec<Rgb> {
    let config = all(effect.clone());
    let devices = [cooler(), memory(4), keyboard()];
    let moment = |i: u32| {
        // Warmer and warmer, for the temperature.
        let sensors = coolant(28.0 + 0.35 * f64::from(i)).snapshot(Duration::ZERO);
        let time = seconds(3.0 + f64::from(i) * 0.433);
        devices.iter().flat_map(|zones| frame_on("d", &config, zones, &sensors, time)).collect::<Vec<_>>()
    };
    (0..70).flat_map(moment).collect()
}

#[test]
fn an_effect_has_a_direction_if_and_only_if_it_can_be_seen() {
    for kind in KINDS {
        let [one, other] = [false, true].map(|reverse| film(&EffectSettings { reverse, ..EffectSettings::usual(kind) }));
        assert_eq!(one != other, kind.has_direction(), "{kind:?}");
    }
}

#[test]
fn every_colour_that_can_be_chosen_can_be_seen_and_no_other() {
    for kind in KINDS {
        let mut effect = effect(kind, &[RED, GREEN, BLUE, Rgb::WHITE, RED, GREEN, BLUE, Rgb::WHITE]);
        // At this speed all of them have their turn within the film.
        effect.speed = 100;
        let before = film(&effect);
        for i in 0..MAX_COLORS {
            let mut changed = effect.clone();
            changed.colors[i] = Rgb::new(120, 60, 7);
            assert_eq!(
                film(&changed) != before,
                kind.colors().contains(&(i + 1)) || i + 1 < *kind.colors().start(),
                "{kind:?}, colour {}",
                i + 1
            );
        }
    }
}

/// Picking an effect has to look good at once: enough light, more than one shade, and nothing that the rules would take away again.
#[test]
fn the_usual_settings_suit_every_effect() {
    for kind in KINDS {
        let usual = EffectSettings::usual(kind);
        assert_eq!(usual.kind, kind);
        assert!(kind.colors().contains(&usual.colors.len()) || *kind.colors().end() == 0, "{kind:?}");
        let config = NoCueConfig { lighting: all(usual.clone()), ..Default::default() };
        assert_eq!(Rules.normalize(config).lighting.effect, usual);
        let film = film(&usual);
        let light = |c: &Rgb| u32::from(c.r.max(c.g).max(c.b));
        let average = film.iter().map(light).sum::<u32>() / film.len() as u32;
        // Dark effects have a few bright spots, and bright ones light up everything.
        assert!(kind == EffectKind::Off || (12..=255).contains(&average), "{kind:?}: {average}");
        assert!(kind == EffectKind::Off || film.iter().map(light).max() >= Some(150), "{kind:?}");
    }
}

/// With the same colours and at the same speed, on at least one of the devices.
#[test]
fn no_two_effects_look_the_same() {
    let films = KINDS.map(|kind| film(&effect(kind, &[Rgb::new(0, 90, 255), Rgb::new(255, 30, 130)])));
    for (i, kind) in KINDS.into_iter().enumerate() {
        for (j, other) in KINDS.into_iter().enumerate().skip(i + 1) {
            // How much of all the light there is differs. Two that are dark for most of the time are not alike because of that.
            let sum = |count: fn(Rgb, Rgb) -> u8| films[i].iter().zip(&films[j]).map(|(a, b)| f64::from(count(*a, *b))).sum::<f64>();
            let apart = sum(distance) / sum(|a, b| a.r.max(a.g).max(a.b).max(b.r).max(b.g).max(b.b));
            assert!(apart >= 0.3, "{kind:?} and {other:?}: {apart:.2}");
        }
    }
}

/// The limits below must not cut off a part of the slider: whoever moves it has to see a difference, from one end to the other.
#[test]
fn every_part_of_the_speed_slider_makes_a_difference() {
    for kind in KINDS.into_iter().filter(|kind| kind.has_speed()) {
        for count in kind.colors() {
            let colors = vec![RED; count];
            let length = |speed| round(&EffectSettings { speed, ..effect(kind, &colors) });
            for speed in 0..100 {
                let faster = length(speed) / length(speed + 1);
                assert!((1.009..1.04).contains(&faster), "{kind:?} with {count} colours, from {speed} to the next: {faster}");
            }
        }
    }
}

// Safety

/// More than three flashes a second can trigger seizures. A flash is counted as for web pages (WCAG 2.3.1): brighter and darker again by at
/// least a tenth of what is possible, from below eight tenths. There it is about a part of the screen, and here about every single LED at
/// every speed, with one colour, with several of the same, and with light and darkness in turns.
fn no_light_flashes_more_than_three_times_a_second(kind: EffectKind) {
    let zones = [
        zone("ring".into(), LedShape::Ring, 0, 24),
        zone("fan".into(), LedShape::Ring, 24, 8),
        zone("strip".into(), LedShape::Strip, 32, 10),
        zone("logo".into(), LedShape::Dot, 42, 1),
        LedZone { offset: 43, ..field(43, &[&[100; 6], &[100, 300, 200]]) },
    ];
    for count in [1, 2, 4, MAX_COLORS] {
        for dark in [Rgb::WHITE, Rgb::BLACK] {
            let colors: Vec<_> = [Rgb::WHITE, dark].into_iter().cycle().take(count).collect();
            for speed in [100, 85] {
                let config = all(EffectSettings { speed, ..effect(kind, &colors) });
                let most = if kind == EffectKind::Rain { 4 } else { 3 };
                let (times, led) = most_flashes(&config, &zones);
                assert!(times <= most, "LED {led} flashes {times} times in a second at speed {speed} with {count} colours and {dark}");
            }
        }
    }
}

/// How often the busiest LED flashes within one second, and which one that is.
fn most_flashes(config: &LightingConfig, zones: &[LedZone]) -> (usize, usize) {
    const RATE: usize = 100;
    /// Since when an LED has been getting brighter or darker, and when it flashed.
    #[derive(Clone, Default)]
    struct Led {
        low: f64,
        high: f64,
        is_up: bool,
        flashes: Vec<usize>,
    }
    let mut leds: Vec<Led> = Vec::new();
    for i in 0..12 * RATE {
        let frame = frame(config, zones, i as f64 / RATE as f64);
        leds.resize(frame.len(), Led { is_up: true, ..Led::default() });
        for (led, color) in leds.iter_mut().zip(frame) {
            // The light of an LED is in proportion to its value, unlike that of a monitor.
            let now = (0.2126 * f64::from(color.r) + 0.7152 * f64::from(color.g) + 0.0722 * f64::from(color.b)) / 255.0;
            (led.low, led.high) = (led.low.min(now), led.high.max(now));
            if led.is_up && led.high - now >= 0.1 {
                (led.is_up, led.low) = (false, now);
            } else if !led.is_up && now - led.low >= 0.1 && led.low < 0.8 {
                (led.is_up, led.high) = (true, now);
                led.flashes.push(i);
            }
        }
    }
    let most = |led: &Led| led.flashes.iter().map(|start| led.flashes.iter().filter(|i| (*start..start + RATE).contains(i)).count()).max();
    leds.iter().enumerate().map(|(i, led)| (most(led).unwrap_or(0), i)).max().unwrap()
}

/// Proof that they are counted: a strobe comes as close to the limit as it may.
#[test]
fn the_check_for_flashes_counts_them() {
    let config = all(EffectSettings { speed: 100, ..effect(EffectKind::Strobe, &[Rgb::WHITE]) });
    assert_eq!(most_flashes(&config, &memory(1)).0, 3);
    assert_eq!(most_flashes(&all(effect(EffectKind::Static, &[RED])), &memory(1)).0, 0);
}

// Shapes

/// Ten keys in a row are a strip.
#[test]
fn a_field_is_crossed_like_a_strip() {
    let row = [field(0, &[&[100; 10]])];
    for kind in [
        EffectKind::Gradient,
        EffectKind::RainbowWave,
        EffectKind::PastelRainbow,
        EffectKind::ColorWave,
        EffectKind::Marquee,
        EffectKind::Spinner,
        EffectKind::Arc,
        EffectKind::Visor,
        EffectKind::Wipe,
        EffectKind::Gate,
        EffectKind::Stack,
    ] {
        for reverse in [false, true] {
            let config = all(EffectSettings { reverse, ..effect(kind, &[RED, GREEN, BLUE]) });
            for i in 0..60 {
                let time = f64::from(i) * 0.171;
                let (keys, strip) = (frame(&config, &row, time), frame(&config, &memory(1), time));
                // The last bit of a number can decide which way it is rounded.
                assert!(keys.iter().zip(&strip).all(|(a, b)| distance(*a, *b) <= 1), "{kind:?} at {time}: {keys:?}\n{strip:?}");
            }
        }
    }
}

/// A row higher or lower makes no difference to what goes from left to right, and a large key counts from its middle.
#[test]
fn keys_above_each_other_have_the_same_colour() {
    let keys = [field(0, &[&[100; 9], &[100, 100, 500, 100, 100]])];
    for kind in [EffectKind::Gradient, EffectKind::RainbowWave, EffectKind::ColorWave, EffectKind::Spinner, EffectKind::Visor] {
        let config = all(effect(kind, &[RED, GREEN, BLUE]));
        for i in 0..20 {
            let frame = frame(&config, &keys, f64::from(i) * 0.31);
            for (above, below) in [(0, 9), (1, 10), (4, 11), (7, 12), (8, 13)] {
                assert!(distance(frame[above], frame[below]) <= 1, "{kind:?}: {frame:?}");
            }
        }
    }
}

/// A logo is one light, however many LEDs it has, and it takes part in everything that moves.
#[test]
fn what_is_seen_as_one_light_has_one_colour_and_does_not_stand_still() {
    for (kind, colors) in KINDS.into_iter().flat_map(|kind| [(kind, &[RED, BLUE][..]), (kind, &[RED])]) {
        let zones = [zone("logo".into(), LedShape::Dot, 0, 3)];
        let config = all(effect(kind, colors));
        let film: Vec<_> = (0..400).map(|i| frame(&config, &zones, f64::from(i) * 0.05)).collect();
        assert!(film.iter().all(|frame| frame[0] == frame[1] && frame[1] == frame[2]), "{kind:?}");
        let change = film.iter().map(|frame| distance(frame[0], film[0][0])).max().unwrap();
        assert_eq!(change > 60, kind.has_speed(), "{kind:?} with {} colours: {change}", colors.len());
    }
}

/// A driver that does not know the places of its keys still gets an effect on all of them.
#[test]
fn a_field_without_places_is_a_strip() {
    let mut keys = field(0, &[&[100; 10]]);
    keys.places.clear();
    for kind in KINDS {
        let config = all(effect(kind, &[RED, BLUE]));
        for i in 0..20 {
            let time = f64::from(i) * 0.4;
            assert_eq!(frame(&config, std::slice::from_ref(&keys), time).len(), 10);
            if !matches!(kind, EffectKind::RandomColors) {
                assert_eq!(frame(&config, std::slice::from_ref(&keys), time), frame(&config, &memory(1), time), "{kind:?}");
            }
        }
    }
    // And one that forgets some leaves no dark key.
    let mut keys = field(0, &[&[100; 10]]);
    keys.places.truncate(4);
    for kind in [EffectKind::Static, EffectKind::RainbowWave, EffectKind::Watercolor] {
        let frame = frame(&all(effect(kind, &[RED, GREEN, BLUE])), std::slice::from_ref(&keys), 0.0);
        assert!(frame.len() == 10 && frame.iter().all(|led| led.r.max(led.g).max(led.b) > 60), "{kind:?}: {frame:?}");
    }
}
