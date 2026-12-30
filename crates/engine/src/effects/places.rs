// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the LEDs of a zone are, so that an effect does not have to know whether it runs around a ring, along a strip or across a keyboard.
use std::f64::consts::TAU;

use nocue_core::{
    color::Rgb,
    device::{LedShape, LedZone, Place},
};

/// One LED as effects see it. All measures along the zone go from 0 to 1 in the direction in which the effect runs: once around a ring, from
/// one end of a strip to the other, and from the left edge of a field to the right one.
#[derive(Clone, Copy)]
pub(super) struct Spot {
    /// Where it is on something that goes round and round. The end of the zone is where it begins again.
    pub at: f64,
    /// Where it is between the two ends: the first LED is at 0 and the last one at 1. The same as `at` on a ring.
    pub across: f64,
    /// What it covers itself.
    pub from: f64,
    pub to: f64,
    plane: Plane,
}

#[derive(Clone, Copy)]
enum Plane {
    Ring,
    Strip,
    /// From the middle, in keys, to the right and down.
    Field(f64, f64),
}

impl Spot {
    /// Where it is on a plane, from the middle of the zone and in keys. A ring is a circle there, so what drifts across it shows no seam.
    pub fn plane(&self) -> (f64, f64) {
        match self.plane {
            Plane::Ring => {
                let (sine, cosine) = (TAU * self.at).sin_cos();
                (1.8 * cosine, 1.8 * sine)
            }
            Plane::Strip => (9.0 * (self.at - 0.5), 0.0),
            Plane::Field(x, y) => (x, y),
        }
    }

    /// As if it was as long as the whole zone.
    pub fn stretched(self) -> Self {
        Self { from: 0.0, to: 1.0, ..self }
    }

    /// How much of it lies between these two, from 0 to 1.
    pub fn overlap(&self, from: f64, to: f64) -> f64 {
        ((to.min(self.to) - from.max(self.from)) / (self.to - self.from)).clamp(0.0, 1.0)
    }
}

/// The edges of a field, in keys.
#[derive(Clone, Copy)]
pub(super) struct Field {
    left: f64,
    top: f64,
    pub width: f64,
    pub height: f64,
}

impl Field {
    /// `None` for a zone of another shape, and for a field whose places nobody knows, which is drawn like a strip.
    pub fn of(zone: &LedZone) -> Option<Self> {
        if zone.shape != LedShape::Field || zone.places.is_empty() {
            return None;
        }
        let edges = zone.places.iter().fold([f64::MAX, f64::MAX, 0.0, 0.0], |[left, top, right, bottom], place| {
            let [x, y, width, height] = keys(*place);
            [left.min(x), top.min(y), right.max(x + width), bottom.max(y + height)]
        });
        let [left, top, right, bottom] = edges;
        // At least one key, so that nothing is ever divided by zero.
        Some(Self { left, top, width: (right - left).max(1.0), height: (bottom - top).max(1.0) })
    }

    fn spot(&self, place: Place, reverse: bool) -> Spot {
        let [x, y, width, height] = keys(place);
        let (from, to) = ((x - self.left) / self.width, (x + width - self.left) / self.width);
        let (from, to) = if reverse { (1.0 - to, 1.0 - from) } else { (from, to) };
        // A key of the usual size is where its left edge is, just as an LED of a strip. A larger one counts from its middle.
        let half = 0.5 / self.width;
        let middle = f64::midpoint(from, to);
        let plane = (middle * self.width - self.width / 2.0, y + height / 2.0 - self.top - self.height / 2.0);
        Spot {
            at: (middle - half).clamp(0.0, 1.0),
            across: ((middle - half) / (1.0 - 2.0 * half).max(0.01)).clamp(0.0, 1.0),
            from,
            to: to.max(from + 0.001),
            plane: Plane::Field(plane.0, plane.1),
        }
    }
}

/// Left, top, width and height, in keys.
fn keys(place: Place) -> [f64; 4] {
    [place.x, place.y, place.width, place.height].map(|hundredths| f64::from(hundredths) / 100.0)
}

/// Gives every LED a colour by where it is, counted from the other end in reverse.
pub(super) fn paint(leds: &mut [Rgb], zone: &LedZone, reverse: bool, mut color: impl FnMut(Spot) -> Rgb) {
    each(leds, zone, reverse, |spot, led| *led = color(spot));
}

/// Goes through all LEDs. What is only ever seen as one light gets the colour of the first one.
pub(super) fn each(leds: &mut [Rgb], zone: &LedZone, reverse: bool, mut draw: impl FnMut(Spot, &mut Rgb)) {
    if zone.shape == LedShape::Dot {
        if let Some((first, others)) = leds.split_first_mut() {
            // Like one LED out of a ring. If it covered the whole way, a light that runs past it would make no difference.
            draw(Spot { at: 0.0, across: 0.5, from: 0.0, to: 0.2, plane: Plane::Field(0.0, 0.0) }, first);
            others.fill(*first);
        }
    } else if let Some(field) = Field::of(zone) {
        // A driver that forgets a place gets the colour of the corner, and no dark key.
        for (led, place) in leds.iter_mut().zip(zone.places.iter().copied().chain(std::iter::repeat(Place::default()))) {
            draw(field.spot(place, reverse), led);
        }
    } else {
        let (count, last) = (zone.count as f64, zone.count.saturating_sub(1));
        let is_ring = zone.shape == LedShape::Ring;
        for (i, led) in leds.iter_mut().enumerate() {
            let i = if reverse { last.saturating_sub(i) } else { i } as f64;
            let across = if is_ring {
                i / count
            } else if zone.count > 1 {
                i / (count - 1.0)
            } else {
                0.5
            };
            let plane = if is_ring { Plane::Ring } else { Plane::Strip };
            draw(Spot { at: i / count, across, from: i / count, to: (i + 1.0) / count, plane }, led);
        }
    }
}

/// How many LEDs, or keys, lie side by side in the direction in which effects run.
pub(super) fn length(zone: &LedZone) -> f64 {
    match zone.shape {
        LedShape::Dot => 1.0,
        _ => Field::of(zone).map_or(zone.count as f64, |field| field.width),
    }
}
