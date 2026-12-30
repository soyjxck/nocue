// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{color::Rgb, screen::SCREEN_SIZE as SIZE};

use super::{
    Ramp,
    ring::{gap, split},
    rounded_box,
};
use crate::{
    arc::Light,
    canvas::{Canvas, MIDDLE, blend, rows_mut},
};

/// Filled from the left, or from below if it stands.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub segments: u32,
    pub colors: Vec<Rgb>,
    pub track: Rgb,
    pub glow: f32,
    /// How much of it is filled, from 0 to 1. `None` when there is no reading.
    pub fill: Option<f32>,
}

impl Bar {
    pub fn draw(&self, canvas: &mut Canvas) {
        let stands = self.height > self.width;
        let (long, thick) = if stands { (self.height, self.width) } else { (self.width, self.height) };
        let half = [long / 2.0, thick / 2.0];
        // Never quite empty: the lowest reading is a dot, a missing one is nothing at all.
        let filled = self.fill.map(|fill| (long * fill).max(thick.min(long)));
        let light = filled.filter(|_| self.glow > 0.0).map(|filled| (Light::new(thick, filled), filled));
        let ramp = Ramp::new(&self.colors);
        let reach = if light.is_some() { Light::REACH } else { 1.0 };
        let pieces = self.segments.max(1) as f32;
        let gap = gap(thick, long / pieces);

        let [middle_x, middle_y] = [MIDDLE + self.x, MIDDLE + self.y];
        let span = |middle: f32, half: f32| {
            (middle - half - reach).clamp(0.0, SIZE as f32) as usize
                ..((middle + half + reach).clamp(0.0, SIZE as f32) as usize + 1).min(SIZE)
        };
        let (columns, lines) = (span(middle_x, self.width / 2.0), span(middle_y, self.height / 2.0));
        for (y, row) in rows_mut(&mut canvas.pixels).enumerate().take(lines.end).skip(lines.start) {
            for (x, pixel) in columns.clone().zip(&mut row[columns.clone()]) {
                let (dx, dy) = (x as f32 + 0.5 - middle_x, y as f32 + 0.5 - middle_y);
                // From the beginning of the bar, and from its middle line.
                let (along, across) = if stands { (half[0] - dy, dx.abs()) } else { (dx + half[0], dy.abs()) };
                if let Some((light, filled)) = &light
                    && let Some(glow) = light.at(across, along)
                {
                    blend(pixel, ramp.at((along.clamp(0.0, *filled)) / long), glow * self.glow);
                }
                if self.segments < 2 {
                    let cover = 0.5 - rounded_box((along - half[0]).abs(), across, half[0], half[1], half[1]);
                    if cover > 0.0 {
                        blend(pixel, self.track, cover);
                        if let Some(filled) = filled {
                            let cover = 0.5 - rounded_box((along - filled / 2.0).abs(), across, filled / 2.0, half[1], half[1]);
                            if cover > 0.0 {
                                blend(pixel, ramp.at((along / long).clamp(0.0, 1.0)), cover);
                            }
                        }
                    }
                } else if (0.0..=long).contains(&along) {
                    let (piece, inside) = split(along / long * pieces, pieces);
                    let step = long / pieces;
                    let cover = 0.5 - rounded_box((inside - 0.5).abs() * step, across, (step - gap) / 2.0, half[1], 2.0);
                    if cover > 0.0 {
                        blend(pixel, self.track, cover);
                        let lit = (self.fill.unwrap_or(0.0) * pieces - piece).clamp(0.0, 1.0);
                        if lit > 0.0 {
                            blend(pixel, ramp.at((piece + 0.5) / pieces), cover.min(1.0) * lit);
                        }
                    }
                }
            }
        }
    }
}
