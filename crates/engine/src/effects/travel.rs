// SPDX-License-Identifier: GPL-3.0-or-later
//! Lights that move along a zone, or through all zones of a device.
use std::f64::consts::TAU;

use nocue_core::{color::Rgb, device::LedShape};

use super::{
    Scene, first,
    places::{Field, length, paint},
    seconds, step, turn, wrap,
};
use crate::blend::{add, brighter, cycle, dim, ease, hue, mix, ramp};

/// The only one here that stands still. On a ring the last colour goes over into the first again.
pub(super) fn gradient(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let fade = scene.fade();
    let colors = if scene.colors.len() > 1 { scene.colors } else { &fade };
    let is_ring = scene.zone.shape == LedShape::Ring;
    paint(leds, scene.zone, scene.effect.reverse, |spot| if is_ring { cycle(colors, spot.at) } else { ramp(colors, spot.across) });
}

pub(super) fn rainbow(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let turn = turn(scene.ticks, seconds(scene.effect));
    paint(leds, scene.zone, scene.effect.reverse, |spot| hue(wrap(spot.at - turn)));
}

pub(super) fn pastel_rainbow(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let turn = turn(scene.ticks, seconds(scene.effect));
    // More white than this, and LEDs show no colour any more.
    paint(leds, scene.zone, scene.effect.reverse, |spot| mix(hue(wrap(spot.at - turn)), Rgb::WHITE, 0.22));
}

pub(super) fn color_wave(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let turn = turn(scene.ticks, seconds(scene.effect));
    paint(leds, scene.zone, scene.effect.reverse, |spot| cycle(scene.colors, wrap(spot.at - turn)));
}

/// All colours twice around a ring or along a strip. Across a field they wind around its middle.
pub(super) fn spiral(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let turn = turn(scene.ticks, seconds(scene.effect));
    let is_field = Field::of(scene.zone).is_some();
    paint(leds, scene.zone, scene.effect.reverse, |spot| {
        let at = if is_field {
            let (x, y) = spot.plane();
            y.atan2(x) / TAU + x.hypot(y) / 10.0
        } else {
            2.0 * spot.at
        };
        cycle(scene.colors, rest(at - turn))
    });
}

/// What is left of a number without its whole turns.
fn rest(turns: f64) -> f64 {
    wrap(turns - turns.floor())
}

/// Two LEDs of light and two of darkness, or about that: the pattern has to close on a ring, if possible with every colour equally often.
pub(super) fn marquee(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let colors = scene.colors.len().max(1);
    let (blocks, most) = ((length(scene.zone) / 4.0).round().max(1.0) as usize, (length(scene.zone) / 2.0) as usize);
    let even = blocks.div_ceil(colors).saturating_mul(colors);
    let blocks = if even <= most { even } else { blocks } as f64;
    let (steps, passed) = step(scene.ticks, seconds(scene.effect));
    let behind = (steps % scene.color_count()) as i64;
    paint(leds, scene.zone, scene.effect.reverse, |spot| {
        let (from, to) = (spot.from * blocks - passed, spot.to * blocks - passed);
        // Most LEDs belong to one block. A space bar can lie across several.
        (from.floor() as i64..=to.floor() as i64).fold(Rgb::BLACK, |light, block| {
            let start = block as f64;
            let level = ((to.min(start + 0.5) - from.max(start)) / (to - from)).max(0.0);
            let color = block.wrapping_sub(behind).rem_euclid(colors as i64);
            add(light, dim(scene.color(color.unsigned_abs()), level))
        })
    });
}

pub(super) fn spinner(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let turn = turn(scene.ticks, seconds(scene.effect));
    let count = length(scene.zone);
    paint(leds, scene.zone, scene.effect.reverse, |spot| spin(scene.colors, wrap(turn - spot.at), count));
}

/// Heads evenly spaced around the zone, each with a tail that fades out before the next head. `behind` is how far this LED is behind the
/// first head, in turns.
fn spin(colors: &[Rgb], behind: f64, count: f64) -> Rgb {
    let heads = colors.len() as f64;
    let place = behind * heads;
    let gap = (place as usize).min(colors.len().saturating_sub(1));
    let distance = place - gap as f64;
    let tail = (1.0 - distance / 0.85).max(0.0);
    // The LED in front of a head lights up as the head comes nearer. Without this, slow spinners move in steps.
    let spacing = (heads / count).min(1.0);
    let front = (1.0 - (1.0 - distance) / spacing).max(0.0);
    // Counted backwards from the first head: the one ahead of this LED, and the one coming up behind it.
    let head = |steps: usize| colors.iter().chain(colors.first()).rev().nth(steps).copied().unwrap_or_default();
    add(dim(head(gap), tail * tail), dim(head(gap.saturating_add(1)), front))
}

/// One bow for each colour. They turn, and take a breath every two turns.
pub(super) fn arc(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let turns = 2.0 * turn(scene.ticks, 2.0 * seconds(scene.effect));
    let count = scene.colors.len() as f64;
    let half = (0.09 + 0.25 * (0.5 - 0.5 * (TAU / 2.0 * turns).cos())) / count;
    paint(leds, scene.zone, scene.effect.reverse, |spot| {
        scene.colors.iter().zip(0_u32..).fold(Rgb::BLACK, |light, (color, i)| {
            let middle = rest(turns + f64::from(i) / count);
            // It can reach over the point where the zone begins again.
            let level: f64 = [-1.0, 0.0, 1.0].iter().map(|round| spot.overlap(middle - half + round, middle + half + round)).sum();
            add(light, dim(*color, level.min(1.0)))
        })
    });
}

/// How bright a place is that a light runs over, back and forth. All in turns: where the light is, when it passes the place on its way out,
/// how large it is and how long it leaves a trail.
fn swing(turn: f64, light: f64, place: f64, passed: f64, size: f64, trail: f64) -> f64 {
    let ahead = (place - light).abs() / size;
    let glow = if ahead < 1.0 { (1.0 - ahead * ahead) * (1.0 - ahead * ahead) } else { 0.0 };
    // It passes every place twice per round, on the way out and on the way back.
    let trail = (1.0 - wrap(turn - passed).min(wrap(turn + passed)) / trail).max(0.0);
    glow.max(trail * trail * trail)
}

/// The next colour for every round, if there are several.
fn tint(scene: &Scene<'_>, round: f64) -> Rgb {
    if scene.colors.len() > 1 { cycle(scene.colors, turn(scene.ticks, round * scene.colors.len() as f64)) } else { first(scene.colors) }
}

/// A light that swings between the two ends and leaves a fading trail.
pub(super) fn visor(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let round = seconds(scene.effect);
    let (turn, tint) = (turn(scene.ticks, round), tint(scene, round));
    let eye = 0.5 - 0.5 * (TAU * turn).cos();
    let shine = |place: f64, passed: f64| dim(tint, swing(turn, eye, place, passed, 0.24, 0.3));
    if scene.zone.shape != LedShape::Ring {
        paint(leds, scene.zone, scene.effect.reverse, |spot| shine(spot.across, passing(spot.across)));
        return;
    }
    // A ring is seen as a disc that the light sweeps across, so both sides light up together. In reverse, LED i stands where LED i + 1
    // would be on the other side.
    let count = scene.zone.count as f64;
    let first = usize::from(scene.effect.reverse);
    for ((led, i), cosine) in leds.iter_mut().zip(first..).zip(cosines(TAU / count).skip(first)) {
        let around = i as f64 / count;
        *led = shine(0.5 - 0.5 * cosine, around.min(1.0 - around));
    }
}

/// cos(0), cos(step), cos(2 * step) and so on for a single call to `cos`: each follows from the two before it.
fn cosines(step: f64) -> impl Iterator<Item = f64> {
    let cosine = step.cos();
    let mut pair = (1.0, cosine);
    std::iter::repeat_with(move || {
        let (this, next) = pair;
        pair = (next, 2.0 * cosine * next - this);
        this
    })
}

/// When the visor passes a place on its way out, in turns: `acos(1 - 2 * place) / TAU`. The polynomial is at most 0.000002 turns off, which
/// is a hundredth of the smallest step in brightness, and needs no trigonometry for every LED.
pub(crate) fn passing(place: f64) -> f64 {
    let end = place.min(1.0 - place);
    let turns = end.sqrt() * ((((0.030122961 * end + 0.003106211) * end + 0.026056352) * end + 0.052909144) * end + 0.318311323);
    if place > 0.5 { 0.5 - turns } else { turns }
}

/// One light runs through all zones of the device to the last one and back. On a field it bounces off all four edges.
pub(super) fn ping_pong(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let round = seconds(scene.effect);
    let tint = tint(scene, round);
    if let Some(field) = Field::of(scene.zone) {
        // Three times to and fro while it goes up and down five times. After that it is back where it was, and on its way there it has been
        // almost everywhere.
        let turn = turn(scene.ticks, 3.0 * round);
        let swing = |turn: f64| 2.0 * (2.0 * rest(turn) - 1.0).abs() - 1.0;
        let lights: [Light; 12] = std::array::from_fn(|i| {
            let (turn, level) = (turn - i as f64 * 0.012 / round.max(1.0), 1.0 - i as f64 / 12.0);
            Light { x: swing(3.0 * turn), y: swing(5.0 * turn + 0.2), level: level * level, color: tint }
        });
        return shine(scene, field, &lights, leds);
    }
    let (turn, ways) = (turn(scene.ticks, round), 2.0 * scene.parts as f64);
    let light = turn.min(1.0 - turn);
    let part = if scene.effect.reverse { scene.parts.saturating_sub(1).saturating_sub(scene.part) } else { scene.part } as f64;
    paint(leds, scene.zone, scene.effect.reverse, |spot| {
        let place = (part + spot.at) / ways;
        dim(tint, swing(turn, light, place, place, 0.2 / ways, 0.9 / ways))
    });
}

/// Up one zone and down the next, for each pair of them. One without a partner is both, and a field has room for a real eight.
pub(super) fn figure_eight(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let turn = turn(scene.ticks, seconds(scene.effect));
    let count = scene.colors.len().max(1) as f64;
    if let Some(field) = Field::of(scene.zone) {
        const TAIL: usize = 20;
        let mut lights = [Light::default(); 8 * TAIL];
        for (i, light) in lights.iter_mut().enumerate() {
            let (head, tail) = (i / TAIL, (i % TAIL) as f64 / TAIL as f64);
            // More colours than there is room for share the way like the others, but nobody sees them.
            let Some(&color) = scene.colors.get(head) else { break };
            let angle = TAU * (turn + head as f64 / count - 0.3 * tail);
            *light = Light { x: angle.sin(), y: (2.0 * angle).sin(), level: (1.0 - tail) * (1.0 - tail), color };
        }
        return shine(scene, field, &lights, leds);
    }
    let is_second = scene.part % 2 == 1;
    let is_alone = !is_second && scene.part.saturating_add(1) == scene.parts;
    let edge = 0.5 / length(scene.zone);
    paint(leds, scene.zone, scene.effect.reverse, |spot| {
        // The last LED of one zone and the first of the next are as far apart as any two others.
        let (up, down) = (spot.from / 2.0, 1.0 - spot.to / 2.0);
        scene.colors.iter().zip(0_u32..).fold(Rgb::BLACK, |light, (color, i)| {
            let level = |place: f64| {
                let behind = rest(turn + f64::from(i) / count - place);
                let tail = (1.0 - behind / 0.32).max(0.0);
                // The LED in front of the light comes on gently, as with the spinner.
                (tail * tail).max(1.0 - (1.0 - behind) / edge)
            };
            let level = if is_alone { level(up).max(level(down)) } else { level(if is_second { down } else { up }) };
            brighter(light, dim(*color, level.max(0.0)))
        })
    });
}

/// A round light on a field. It moves from -1 to 1 in both directions, and that is from edge to edge.
#[derive(Clone, Copy, Default)]
struct Light {
    x: f64,
    y: f64,
    level: f64,
    color: Rgb,
}

fn shine(scene: &Scene<'_>, field: Field, lights: &[Light], leds: &mut [Rgb]) {
    // In keys.
    const RADIUS: f64 = 1.5;
    let (right, down) = ((field.width / 2.0 - 0.5).max(0.0), (field.height / 2.0 - 0.5).max(0.0));
    paint(leds, scene.zone, scene.effect.reverse, |spot| {
        let (x, y) = spot.plane();
        lights.iter().fold(Rgb::BLACK, |sum, light| {
            let away = (x - right * light.x).hypot(y - down * light.y) / RADIUS;
            if away >= 1.0 { sum } else { brighter(sum, dim(light.color, light.level * (1.0 - away * away))) }
        })
    });
}

/// One colour after the other. With only one it takes turns with darkness.
pub(super) fn wipe(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let fade = scene.fade();
    let scene = &Scene { colors: if scene.colors.len() > 1 { scene.colors } else { &fade }, ..*scene };
    let (color, passed, _) = scene.color_in_turn();
    let before = scene.color_before();
    let soft = (1.5 / length(scene.zone)).clamp(0.05, 0.5);
    // Everything stays full for a moment before the next one comes.
    let front = (passed / 0.85).min(1.0) * (1.0 + soft);
    paint(leds, scene.zone, scene.effect.reverse, |spot| mix(before, color, ease(((front - spot.at) / soft).clamp(0.0, 1.0))));
}

/// From the point opposite of where a ring begins, and from both ends of everything else.
pub(super) fn gate(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let (color, passed, _) = scene.color_in_turn();
    let shut = 0.5 - 0.5 * (TAU * passed).cos();
    let soft = (2.5 / length(scene.zone)).clamp(0.08, 0.6);
    let is_ring = scene.zone.shape == LedShape::Ring;
    paint(leds, scene.zone, false, |spot| {
        let middle = (2.0 * spot.across - 1.0).abs();
        let away = if is_ring != scene.effect.reverse { middle } else { 1.0 - middle };
        dim(color, ((shut * (1.0 + soft) - away) / soft).clamp(0.0, 1.0))
    });
}

/// Every piece runs up to the last one, until there is no room left. Then all of it fades, and it begins again.
pub(super) fn stack(scene: &Scene<'_>, leds: &mut [Rgb]) {
    let pieces = (length(scene.zone) / 2.0).round().clamp(2.0, 8.0) as u32;
    let count = f64::from(pieces);
    // In steps of one piece: the way of all of them, a rest, and the time it takes to fade.
    let (way, stay, fade) = (count * (count + 1.0) / 2.0, 0.8 * count, 0.5 * count);
    let mut passed = turn(scene.ticks, seconds(scene.effect)) * (way + stay + fade);
    let level = (1.0 - (passed - way - stay) / fade).clamp(0.0, 1.0);
    // How many have arrived, and how far the next one has come.
    let mut done = 0_u32;
    while done < pieces && passed >= f64::from(pieces.saturating_sub(done)) {
        passed -= f64::from(pieces.saturating_sub(done));
        done = done.saturating_add(1);
    }
    paint(leds, scene.zone, scene.effect.reverse, |spot| {
        // A single light fills up instead.
        let spot = if scene.zone.shape == LedShape::Dot { spot.stretched() } else { spot };
        (0..pieces.min(done.saturating_add(1))).fold(Rgb::BLACK, |light, piece| {
            let end = if piece < done { count - f64::from(piece) } else { passed };
            add(light, dim(scene.color(u64::from(piece)), level * spot.overlap((end - 1.0) / count, end / count)))
        })
    });
}
