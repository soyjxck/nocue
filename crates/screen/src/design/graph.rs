// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{color::Rgb, screen::SCREEN_SIZE as SIZE};

use super::Ramp;
use crate::canvas::{Canvas, MIDDLE, Point, blend};

/// The last minutes of a reading, with now at the right end.
#[derive(Clone, Debug, PartialEq)]
pub struct Graph {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub thickness: f32,
    /// From the bottom to the top.
    pub colors: Vec<Rgb>,
    pub glow: f32,
    /// How high each reading is, out of `Graph::STEPS`, from the oldest to the newest. `None` where there is none.
    pub points: Vec<Option<u16>>,
}

impl Graph {
    /// Finer than any screen.
    pub const STEPS: f32 = 1920.0;

    pub fn draw(&self, canvas: &mut Canvas) {
        let ramp = Ramp::new(&self.colors);
        let (left, top) = (MIDDLE + self.x - self.width / 2.0, MIDDLE + self.y - self.height / 2.0);
        let bottom = top + self.height;
        let step = self.width / (self.points.len().max(2) - 1) as f32;
        let place = |(i, point): (usize, &Option<u16>)| -> Option<Point> {
            Some([left + i as f32 * step, bottom - f32::from((*point)?) / Self::STEPS * self.height])
        };
        let places: Vec<Option<Point>> = self.points.iter().enumerate().map(place).collect();
        let half = self.thickness / 2.0;
        let columns =
            (left - half - 1.0).clamp(0.0, SIZE as f32) as usize..((left + self.width + half + 2.0).clamp(0.0, SIZE as f32) as usize);
        let lines = (top - half - 1.0).clamp(0.0, SIZE as f32) as usize..((bottom + half + 2.0).clamp(0.0, SIZE as f32) as usize);
        for x in columns {
            let at = x as f32 + 0.5;
            // Everything that may touch this column.
            let first = (((at - left - half - 1.0) / step).max(0.0) as usize).min(places.len());
            let last = (((at - left + half + 1.0) / step).max(0.0) as usize + 2).min(places.len());
            let near = &places[first.min(last)..last];
            // The height of the line right here, for what is below it.
            let here = near.windows(2).enumerate().find_map(|(i, pair)| {
                let (a, b) = (pair[0]?, pair[1]?);
                let part = (at - a[0]) / (b[0] - a[0]);
                ((0.0..=1.0).contains(&part) || (first + i == 0 && part < 0.0)).then(|| a[1] + (b[1] - a[1]) * part.clamp(0.0, 1.0))
            });
            for y in lines.clone() {
                let middle = y as f32 + 0.5;
                let color = ramp.at(((bottom - middle) / self.height).clamp(0.0, 1.0));
                let pixel = &mut canvas.pixels[y * SIZE + x];
                if let Some(here) = here
                    && middle > here
                    && middle < bottom
                {
                    // Fades towards the bottom.
                    let part = (bottom - middle) / (bottom - here).max(1.0);
                    blend(pixel, color, (0.10 + 0.30 * part) * (0.5 + self.glow * 0.5) * (middle - here).min(1.0));
                }
                let distance = near.windows(2).filter_map(|pair| Some(to_line([at, middle], pair[0]?, pair[1]?))).fold(f32::MAX, f32::min);
                let cover = half + 0.5 - distance;
                if cover > 0.0 {
                    blend(pixel, color, cover);
                }
            }
        }
        // Now.
        if let Some(Some(end)) = places.last() {
            let color = ramp.at((bottom - end[1]) / self.height);
            canvas.disc(*end, self.thickness * 1.25, color);
            canvas.disc(*end, self.thickness * 0.6, Rgb::WHITE);
        }
    }
}

fn to_line(p: Point, a: Point, b: Point) -> f32 {
    let along = [b[0] - a[0], b[1] - a[1]];
    let square = along[0] * along[0] + along[1] * along[1];
    let part = if square > 0.0 { ((p[0] - a[0]) * along[0] + (p[1] - a[1]) * along[1]) / square } else { 0.0 };
    let part = part.clamp(0.0, 1.0);
    let (dx, dy) = (p[0] - a[0] - along[0] * part, p[1] - a[1] - along[1] * part);
    (dx * dx + dy * dy).sqrt()
}
