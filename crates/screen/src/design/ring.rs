// SPDX-License-Identifier: GPL-3.0-or-later
use std::f32::consts::TAU;

use nocue_core::color::Rgb;

use super::{LOOP, Ramp, rounded_box};
use crate::{
    arc::{Arc, Light, Line, around},
    canvas::{Canvas, MIDDLE, blend},
};

/// Part of a ring, from its beginning up to a reading. In one piece it has round ends, and otherwise nearly square pieces.
#[derive(Clone, Debug, PartialEq)]
pub struct Ring {
    /// From the middle of the screen.
    pub x: f32,
    pub y: f32,
    /// Of the line in the middle of it.
    pub radius: f32,
    pub thickness: f32,
    /// Clockwise from the top, in degrees.
    pub from: f32,
    pub sweep: f32,
    pub segments: u32,
    /// Along the whole scale, so that the end of the filled part has the colour of the reading.
    pub colors: Vec<Rgb>,
    pub track: Rgb,
    pub glow: f32,
    /// How much of it is filled, from 0 to 1. `None` when there is no reading.
    pub fill: Option<f32>,
    /// How many times the pattern repeats in one loop.
    pub motion: u8,
}

impl Ring {
    pub fn draw(&self, canvas: &mut Canvas, phase: u16) {
        let pieces = self.segments.max(1) as f32;
        let is_closed = self.sweep.abs() >= 360.0;
        // Only a uniform closed ring looks the same after a turn of one segment.
        let repeats = is_closed && self.fill == Some(1.0) && self.colors.windows(2).all(|pair| pair[0] == pair[1]);
        let turn = if repeats { 360.0 / pieces } else { 360.0 };
        let turned = f32::from(self.motion) * f32::from(phase) / f32::from(LOOP) * turn;
        let middle = [MIDDLE + self.x, MIDDLE + self.y];
        let arc = Arc { middle, radius: self.radius, width: self.thickness, from: self.from + turned - 90.0, sweep: self.sweep };
        let (whole, filled) = (Line::new(&arc, 1.0), self.fill.map(|fill| Line::new(&arc, fill.max(0.001))));
        let round = TAU * self.radius;
        let light = filled.as_ref().filter(|_| self.glow > 0.0).map(|line| Light::new(self.thickness, line.turns * round));
        let ramp = Ramp::new(&self.colors);
        let reach = if light.is_some() { Light::REACH } else { 1.0 };
        let half = self.thickness / 2.0;

        around(canvas, middle, self.radius, half + reach, |pixel, place| {
            let along = whole.along(place.turn);
            let across = (place.radius - self.radius).abs();
            let part = (along / whole.turns).clamp(0.0, 1.0);
            if let (Some(light), Some(line)) = (&light, &filled) {
                // A ring without ends is lit all around.
                let along = if is_closed && self.fill == Some(1.0) { line.turns / 2.0 } else { line.along(place.turn) };
                if let Some(glow) = light.at(across, along * round) {
                    blend(pixel, ramp.at(part.min(self.fill.unwrap_or(0.0))), glow * self.glow);
                }
            }
            if across > half + 1.0 {
                return;
            }
            if self.segments < 2 {
                let cover = half + 0.5 - if is_closed { across } else { whole.distance(&place, along) };
                if cover > 0.0 {
                    blend(pixel, self.track, cover);
                }
                if let (Some(line), Some(fill)) = (&filled, self.fill) {
                    let along = line.along(place.turn);
                    let distance = if is_closed && fill >= 1.0 { across } else { line.distance(&place, along) };
                    let cover = half + 0.5 - distance;
                    if cover > 0.0 {
                        blend(pixel, ramp.at((along / whole.turns).clamp(0.0, fill)), cover);
                    }
                }
            } else if is_closed || (0.0..=whole.turns).contains(&along) {
                let (piece, inside) = split(part * pieces, pieces);
                // The gaps are equally wide at the inner and the outer edge.
                let long = whole.turns / pieces * TAU * place.radius / 2.0 - gap(self.thickness, whole.turns * round / pieces) / 2.0;
                let beside = (inside - 0.5).abs() * whole.turns / pieces * TAU * place.radius;
                let cover = 0.5 - rounded_box(beside, across, long, half, 2.0);
                if cover > 0.0 {
                    blend(pixel, self.track, cover);
                    let lit = (self.fill.unwrap_or(0.0) * pieces - piece).clamp(0.0, 1.0);
                    if lit > 0.0 {
                        blend(pixel, ramp.at((piece + 0.5) / pieces), cover.min(1.0) * lit);
                    }
                }
            }
        });
    }
}

/// In which piece something is, and where in there.
pub fn split(at: f32, pieces: f32) -> (f32, f32) {
    let piece = ((at as i32) as f32).min(pieces - 1.0);
    (piece, at - piece)
}

/// Between pieces that are this thick, and this far from one to the next.
pub fn gap(thickness: f32, step: f32) -> f32 {
    (thickness * 0.3).clamp(2.0, 7.0).min(step * 0.5)
}
