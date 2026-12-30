// SPDX-License-Identifier: GPL-3.0-or-later
//! Effects without a visible order: weather, water, fire and the sky.
use std::f64::consts::TAU;

use nocue_core::{color::Rgb, device::LedShape};

use super::{
    Scene,
    chance::{clouds, drift, hash, part, parts},
    first, nth,
    places::{Field, Spot, each, length, paint},
    seconds, step, whole_ticks, wrap,
};
use crate::blend::{add, brighter, cycle, dim, mix, ramp};

/// Drops that run down a strip or a field, and splash on a ring.
pub(super) fn rain(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let (zone, field) = (scene.zone, Field::of(scene.zone));
    let period = whole_ticks(seconds(scene.effect));
    let count = length(zone);
    // Each lane has room for one drop per period, and the lanes take turns.
    let lanes = match field {
        Some(field) => (field.width / 1.3).clamp(3.0, 16.0) as u64,
        None if zone.shape == LedShape::Ring && zone.count > 12 => 5,
        None => 3,
    };
    let shift = period.get().checked_div(lanes).unwrap_or_default();
    for lane in 0..lanes {
        let ticks = scene.ticks.wrapping_add(shift.wrapping_mul(lane));
        // The zone's place in the device makes the fans differ from each other. The device itself has no say, so equal devices show the same.
        let [away, speed, delay, tint, hit] = parts(hash(ticks / period, lane, zone.offset));
        // One drop in four stays away, and the others differ in when they fall and how fast. Real rain has no rhythm.
        if away < 0.25 {
            continue;
        }
        let span = 0.4 + 0.15 * speed;
        let life = ((ticks % period) as f64 / period.get() as f64 - (1.0 - span) * delay) / span;
        if life <= 0.0 || life >= 1.0 {
            continue;
        }
        let color = nth(scene.colors, (tint * scene.colors.len() as f64) as usize);
        let level = |spot: Spot| match field {
            Some(field) => {
                let (_, y) = spot.plane();
                let down = (if scene.effect.reverse { -y } else { y }) + field.height / 2.0;
                // Only the keys right below it get wet. A large one does as a whole.
                let beside = (spot.from - hit).max(hit - spot.to).max(0.0) * field.width;
                (1.0 - 3.0 * beside).max(0.0) * trickle(down, field.height, life)
            }
            None if zone.shape == LedShape::Ring => splash(spot.at, hit, count, life, span * period.get() as f64 / 1e7),
            None => fall(spot.at, count, life),
        };
        each(leds, zone, scene.effect.reverse && field.is_none(), |spot, led| *led = brighter(*led, dim(color, level(spot))));
    }
}

/// A drop that hits a ring: a quick flash that spreads and fades.
fn splash(place: f64, hit: f64, count: f64, life: f64, seconds: f64) -> f64 {
    let distance = (place - hit).abs();
    let distance = distance.min(1.0 - distance) / (1.5 / count + 0.12 * life);
    if distance >= 1.0 {
        return 0.0;
    }
    let rise = (life * seconds / 0.12).min(1.0);
    rise * (1.0 - life) * (1.0 - life) * (1.0 - distance * distance) * (1.0 - distance * distance)
}

/// A drop that runs down a strip with a tail behind it. It starts and ends outside the strip.
fn fall(place: f64, count: f64, life: f64) -> f64 {
    const TAIL: f64 = 0.6;
    let edge = 1.0 / count;
    let behind = -edge + life * (1.0 + edge + TAIL) - place;
    if behind < 0.0 {
        return (1.0 + behind / edge).max(0.0);
    }
    let fade = (1.0 - behind / TAIL).max(0.0);
    fade * fade
}

/// The same across a field, where all measures are keys: `down` is how far this one is from the top.
fn trickle(down: f64, height: f64, life: f64) -> f64 {
    const TAIL: f64 = 2.8;
    let behind = -1.0 + life * (height + 1.0 + TAIL) - down;
    if behind < 0.0 {
        return (1.0 + behind).max(0.0);
    }
    let fade = (1.0 - behind / TAIL).max(0.0);
    fade * fade
}

/// One wave after another, each from a point of its own. On a ring it runs both ways until it meets itself on the other side.
pub(super) fn ripple(scene: &Scene<'_>, leds: &mut [Rgb]) {
    const WAVES: u64 = 2;
    let (zone, field) = (scene.zone, Field::of(scene.zone));
    let period = whole_ticks(seconds(scene.effect));
    let wide = field.map_or(1.0, |field| field.width);
    for wave in 0..WAVES {
        let ticks = scene.ticks.wrapping_add((period.get() / WAVES).wrapping_mul(wave));
        let number = ticks / period;
        let life = (ticks % period) as f64 / period.get() as f64;
        let [right, down, ..] = parts(hash(number, wave.wrapping_add(16), zone.offset));
        let color = scene.color(number.wrapping_mul(WAVES).wrapping_add(wave));
        // How far the crest has come, and how far it reaches to both sides. On a field that is keys, and elsewhere a part of the whole.
        let (crest, width) = match zone.shape {
            _ if field.is_some() => (0.65 * wide * life, 1.4),
            LedShape::Ring => (0.62 * life, (1.2 / length(zone)).max(0.09)),
            _ => (1.05 * life, (1.2 / length(zone)).max(0.1)),
        };
        // It gets weaker as it spreads, and comes up fast without starting from nothing to full.
        let strength = (life / 0.06).min(1.0) * (1.0 - life) * (1.0 - life * life);
        each(leds, zone, false, |spot, led| {
            let away = match field {
                Some(field) => {
                    let (x, y) = spot.plane();
                    (x - (right - 0.5) * field.width).hypot(y - (down - 0.5) * field.height)
                }
                None if zone.shape == LedShape::Ring => {
                    let away = (spot.at - right).abs();
                    away.min(1.0 - away)
                }
                None => (spot.at - right).abs(),
            };
            let beside = (away - crest).abs() / width;
            if beside < 1.0 {
                *led = brighter(*led, dim(color, strength * (1.0 - beside * beside) * (1.0 - beside * beside)));
            }
        });
    }
}

/// Every zone lies somewhere else under the same sky, or all fans would look alike.
fn elsewhere(scene: &Scene<'_>) -> f64 {
    7.3 * scene.part as f64
}

/// Soft patches of colour that run into each other. Always bright.
pub(super) fn watercolor(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let length = seconds(scene.effect);
    let (patches, wash) = (step(scene.ticks, length), step(scene.ticks, 0.7 * length));
    paint(leds, scene.zone, false, |spot| {
        let (x, y) = spot.plane();
        let y = y + elsewhere(scene);
        // Twice through all colours, so that no colour is always in the middle of the others.
        let color = cycle(scene.colors, wrap(2.0 * clouds(0.15 * x, 0.2 * y, patches, 1) % 1.0));
        dim(color, 0.55 + 0.45 * clouds(0.4 * x, 0.5 * y, wash, 2))
    });
}

/// Dark clouds in space, and now and then a star in front of them.
pub(super) fn nebula(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let length = seconds(scene.effect);
    let (gas, dust) = (step(scene.ticks, length), step(scene.ticks, 0.6 * length));
    let mut number = 0_usize;
    paint(leds, scene.zone, false, |spot| {
        let (x, y) = spot.plane();
        let y = y + elsewhere(scene);
        let color = cycle(scene.colors, wrap(1.5 * clouds(0.2 * x, 0.3 * y, gas, 3) % 1.0));
        let cloud = clouds(0.35 * x, 0.45 * y, dust, 4);
        number = number.saturating_add(1);
        add(dim(color, 0.05 + 0.75 * cloud * cloud), dim(mix(color, Rgb::WHITE, 0.8), star(scene, number)))
    });
}

/// Every LED has its own time for a star, and mostly there is none.
fn star(scene: &Scene<'_>, led: usize) -> f64 {
    /// How long there is at most one, and how long one shines, in seconds.
    const TIME: f64 = 8.0;
    const SHINE: f64 = 1.1;
    let seed = hash(scene.part as u64, 2, led);
    let (number, passed) = step(scene.ticks.wrapping_add(seed >> 20), TIME);
    let passed = passed * TIME / SHINE;
    if passed >= 1.0 || part(hash(number, 3, led)) > 0.2 {
        return 0.0;
    }
    let level = 0.5 - 0.5 * (TAU * passed).cos();
    level * level
}

/// Like candles behind glass: every light sways a little, trembles on its own, and at times almost goes out.
pub(super) fn flicker(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let length = seconds(scene.effect);
    let time = |part: f64| step(scene.ticks, part * length);
    let (slow, fast, faster) = (time(1.5), time(0.35), time(0.25));
    let sway = 0.85 + 0.15 * drift(hash(scene.part as u64, 4, 0), slow);
    let mut number = 0_usize;
    paint(leds, scene.zone, false, |_| {
        number = number.saturating_add(1);
        let seed = hash(scene.part as u64, 5, number);
        let tremble = 0.5 + 0.5 * drift(seed, fast);
        // Below this the light nearly goes out.
        let gasp = (drift(seed ^ 1, faster) / 0.35).min(1.0);
        dim(ramp(scene.colors, drift(seed ^ 2, slow)), sway * tremble * (0.15 + 0.85 * gasp))
    });
}

/// Dark clouds with lightning in the second colour, or white. All zones see the same lightning, and some of them more of it.
pub(super) fn storm(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let length = seconds(scene.effect);
    let (number, passed) = step(scene.ticks, length);
    let [is_there, when, second, strength, place] = parts(hash(number, 6, 0));
    // At least 1.1 seconds lie between one lightning and the next, and each has two strokes. So there are never more than three flashes in a
    // second, because more can trigger seizures.
    let since = passed * length - when * (length - 1.1).max(0.0);
    let bolt = if is_there < 0.8 && since > 0.0 {
        stroke(since, 0.07) + (0.5 + 0.5 * second) * stroke(since - 0.16 - 0.12 * strength, 0.2)
    } else {
        0.0
    };
    let near = 0.35 + 0.65 * part(hash(number, 7, scene.part));
    let (dark, bright) = (first(scene.colors), scene.colors.get(1).copied().unwrap_or(Rgb::WHITE));
    let sky = step(scene.ticks, 3.0);
    let field = Field::of(scene.zone);
    paint(leds, scene.zone, false, |spot| {
        let (x, y) = spot.plane();
        let cloud = clouds(0.3 * x, 0.4 * (y + elsewhere(scene)), sky, 8);
        // Across a field it is brightest where it comes down.
        let near = field.map_or(near, |field| {
            let away = 3.0 * (spot.at - place) * field.width / (field.width + 6.0);
            0.25 + 0.75 / (1.0 + away * away)
        });
        add(dim(dark, 0.1 + 0.55 * cloud), dim(bright, (near * bolt).min(1.0)))
    });
}

/// Up at once, but not from one frame to the next, and gone after a few times `fade`.
fn stroke(since: f64, fade: f64) -> f64 {
    if since <= 0.0 { 0.0 } else { (since / 0.03).min(1.0) * (-(since - 0.03).max(0.0) / fade).exp() }
}
