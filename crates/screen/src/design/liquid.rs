// SPDX-License-Identifier: GPL-3.0-or-later
use std::f32::consts::TAU;

use nocue_core::{color::Rgb, screen::SCREEN_SIZE as SIZE};

use super::{LOOP, Ramp};
use crate::{
    canvas::{Canvas, MIDDLE, blend, rows_mut},
    shade,
};

/// Stands as high in a round vessel as the reading is on its scale. Two waves run through it, one behind the other.
#[derive(Clone, Debug, PartialEq)]
pub struct Liquid {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    /// From the bottom of the vessel to its top.
    pub colors: Vec<Rgb>,
    /// The empty vessel. `None` leaves what is behind it.
    pub track: Option<Rgb>,
    /// In pixels from the bottom. `None` when there is no reading.
    pub level: Option<u16>,
    pub motion: u8,
}

/// How long and how high a wave is, as a part of the radius, and how it runs.
struct Wave {
    length: f32,
    height: f32,
    way: f32,
    shift: f32,
    strength: f32,
}

const WAVES: [Wave; 2] = [
    Wave { length: 1.7, height: 0.045, way: -1.0, shift: 0.35, strength: 0.42 },
    Wave { length: 2.2, height: 0.035, way: 1.0, shift: 0.0, strength: 0.93 },
];

impl Liquid {
    pub fn draw(&self, canvas: &mut Canvas, phase: u16) {
        let [middle_x, middle_y] = [MIDDLE + self.x, MIDDLE + self.y];
        let bottom = middle_y + self.radius;
        let ramp = Ramp::new(&self.colors);
        let round = f32::from(phase) / f32::from(LOOP) * f32::from(self.motion);
        // The height of both surfaces above each column.
        let surfaces = WAVES.each_ref().map(|wave| -> Vec<f32> {
            let Some(level) = self.level else { return vec![f32::MAX; SIZE] };
            let level = f32::from(level);
            // Calm where there is hardly any liquid, or hardly any air.
            let calm = (level.min(2.0 * self.radius - level) / (self.radius * 0.15)).clamp(0.0, 1.0);
            let height = wave.height * self.radius * calm;
            let at = |x: usize| {
                let turn = TAU * ((x as f32 - middle_x) / (wave.length * self.radius) + wave.way * round + wave.shift);
                bottom - level + height * (turn.sin() + 0.25 * (2.0 * turn).sin())
            };
            (0..SIZE).map(at).collect()
        });
        for (y, row) in rows_mut(&mut canvas.pixels).enumerate() {
            let dy = y as f32 + 0.5 - middle_y;
            let half = ((self.radius + 0.5) * (self.radius + 0.5) - dy * dy).max(0.0).sqrt();
            let from = (middle_x - half).max(0.0) as usize;
            let to = ((middle_x + half) as usize + 1).min(SIZE);
            if half == 0.0 || from >= to {
                continue;
            }
            let color = ramp.at(((bottom - y as f32) / (2.0 * self.radius)).clamp(0.0, 1.0));
            let bright = shade::mix(color, Rgb::WHITE, 0.55);
            for (x, pixel) in (from..to).zip(&mut row[from..to]) {
                let dx = x as f32 + 0.5 - middle_x;
                // Only near the edge of the vessel does it matter how far away that is.
                let inside =
                    if dx.abs() + 2.0 < half - 2.0 { 1.0 } else { (self.radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0) };
                if inside == 0.0 {
                    continue;
                }
                if let Some(track) = self.track {
                    blend(pixel, track, inside);
                }
                for (wave, surface) in WAVES.iter().zip(&surfaces) {
                    let deep = y as f32 + 1.0 - surface[x];
                    if deep > 0.0 {
                        blend(pixel, color, deep.min(1.0) * inside * wave.strength);
                    }
                }
                // Light on the surface of the wave in front.
                let deep = y as f32 + 1.0 - surfaces[1][x];
                if deep > 0.0 && deep < 4.0 {
                    blend(pixel, bright, (deep.min(1.0) * (4.0 - deep) / 3.0).min(1.0) * inside * 0.7);
                }
            }
        }
    }
}
