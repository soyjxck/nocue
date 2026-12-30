// SPDX-License-Identifier: GPL-3.0-or-later
//! Effects that give a whole zone one colour at a time.
use std::f64::consts::TAU;

use nocue_core::{color::Rgb, config::EffectSettings, device::LedShape, sensor::SensorSnapshot};

use super::{
    Scene,
    chance::{hash, part},
    first, nth,
    places::{Field, paint},
    seconds, step, turn, wrap,
};
use crate::blend::{cycle, dim, ease, hue, mix, ramp};

/// One breath per colour. The colour changes while the light is out.
pub(super) fn breathing(scene: &Scene<'_>) -> Rgb {
    let (color, passed, _) = scene.color_in_turn();
    let level = 0.5 - 0.5 * (TAU * passed).cos();
    // LEDs look bright early, so a plain sine seems to stay on for most of the time.
    dim(color, level.powf(1.6))
}

/// The second beat is weaker, as with a real heart.
pub(super) fn heartbeat(scene: &Scene<'_>) -> Rgb {
    let (color, passed, _) = scene.color_in_turn();
    let beat = |middle: f64, width: f64| {
        let away = ((passed - middle) / width).abs();
        if away < 1.0 { 0.5 + 0.5 * (TAU / 2.0 * away).cos() } else { 0.0 }
    };
    dim(color, beat(0.14, 0.14) + 0.55 * beat(0.42, 0.16))
}

pub(super) fn strobe(scene: &Scene<'_>) -> Rgb {
    // So short that nobody sees it, but a flash that starts in the middle of a frame does not come out weaker than the others.
    const EDGE: f64 = 0.02;
    let (color, passed, seconds) = scene.color_in_turn();
    let (time, on) = (passed * seconds, (0.2 * seconds).clamp(0.08, 0.2));
    dim(color, (time / EDGE).min((on - time) / EDGE).clamp(0.0, 1.0))
}

pub(super) fn color_cycle(scene: &Scene<'_>) -> Rgb {
    let several = scene.colors.len() > 1;
    let steps = if several { scene.colors.len() } else { 6 };
    let at = turn(scene.ticks, seconds(scene.effect) * steps as f64);
    let at = if scene.effect.reverse { wrap(-at) } else { at };
    if several { cycle(scene.colors, at) } else { hue(at) }
}

/// A missing reading shows the first colour dimmed: no alarm, but clearly not a temperature.
pub(super) fn temperature(effect: &EffectSettings, colors: &[Rgb], sensors: &SensorSnapshot) -> Rgb {
    match sensors.get(&effect.sensor_id) {
        Some(value) if value >= effect.high => ramp(colors, 1.0),
        Some(value) if value > effect.low && effect.high > effect.low => ramp(colors, (value - effect.low) / (effect.high - effect.low)),
        Some(value) if !value.is_nan() => first(colors),
        _ => dim(first(colors), 0.25),
    }
}

/// On a field every key has a colour of its own, everywhere else every zone.
pub(super) fn random_colors(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let length = seconds(scene.effect);
    let color = |key: usize| {
        let seed = hash(scene.part as u64, 1, key);
        // Nobody changes at the same moment as its neighbour.
        let (step, passed) = step(scene.ticks.wrapping_add(seed >> 20), length);
        // For the first half of its time a colour stays as it is.
        mix(pick(scene.colors, step, seed), pick(scene.colors, step.wrapping_add(1), seed), ease((2.0 * passed - 1.0).max(0.0)))
    };
    if scene.zone.shape == LedShape::Field {
        leds.iter_mut().enumerate().for_each(|(key, led)| *led = color(key.saturating_add(1)));
    } else {
        leds.fill(color(0));
    }
}

/// Looks random, but never takes the same colour twice in a row: every step goes on by the golden section of all there are. With only one
/// colour to choose from, that is the whole colour wheel.
fn pick(colors: &[Rgb], step: u64, seed: u64) -> Rgb {
    const GOLDEN: u64 = 0x61C8_8646_80B5_83EB;
    let at = part(seed.wrapping_add(step.wrapping_mul(GOLDEN)));
    match colors.len() {
        0 | 1 => hue(at),
        // The golden section of two is less than one of them.
        2 => nth(colors, usize::from(seed.wrapping_add(step) % 2 == 1)),
        count => nth(colors, (at * count as f64) as usize),
    }
}

/// From zone to zone. A field has only itself, so there it goes from row to row.
pub(super) fn relay(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let turn = turn(scene.ticks, seconds(scene.effect));
    let place = |at: f64| if scene.effect.reverse { 1.0 - at } else { at };
    if let Some(field) = Field::of(scene.zone) {
        paint(leds, scene.zone, false, |spot| cycle(scene.colors, wrap(place(0.5 + spot.plane().1 / field.height) - turn)));
    } else {
        leds.fill(cycle(scene.colors, wrap(place(scene.part as f64 / scene.parts as f64) - turn)));
    }
}
