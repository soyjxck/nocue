// SPDX-License-Identifier: GPL-3.0-or-later
use std::ops::Range;

use nocue_core::screen::SCREEN_SIZE as SIZE;

use super::{
    placing::{Color, HALF, Part, Vector, dot},
    scaler::{add, catmull_rom, rounded},
};
use crate::canvas::Pixel;

/// Scales and turns a picture by any angle, in one step. Each pixel of the original is spread over the pixels of the screen around the place
/// where it belongs, with the same filter as in `Scaler`. In the end every sum is divided by how much went into it.
pub struct Slanted {
    pub part: Part,
    /// Of the stored picture.
    size: [f64; 2],
    middle: Vector,
    step: f64,
    /// Where its axes point on the screen.
    axes: [Vector; 2],
    moved: Vector,
    /// How far a pixel is spread, in pixels of the screen.
    reach: f32,
    /// The filter, by the distance as a part of `reach`.
    filter: Vec<f32>,
    sums: Vec<Color>,
    counts: Vec<f32>,
    /// Weights of one pixel, only kept here to save memory from being asked for again and again.
    across: Vec<f32>,
}

const FINE: usize = 1024;

impl Slanted {
    pub fn new(size: [usize; 2], middle: Vector, step: f64, axes: [Vector; 2], moved: Vector) -> Self {
        let reach = 2.0 * (1.0 / step).max(1.0);
        // The circle that can be seen, in the stored picture. One pixel more on each side does no harm.
        let around = (HALF + 1.0 + reach) * step;
        let needed = |i: usize| {
            let at = middle[i] - dot(moved, axes[i]) * step;
            let within = |at: f64| (at.max(0.0) as usize).min(size[i] - 1);
            within(at - around)..within(at + around) + 1
        };
        let (x, y) = (needed(0), needed(1));
        Self {
            part: Part { left: x.start, top: y.start, width: x.len(), height: y.len() },
            size: size.map(|long| long as f64),
            middle,
            step,
            axes,
            moved,
            reach: reach as f32,
            filter: (0..=FINE).map(|i| catmull_rom(2.0 * i as f32 / FINE as f32)).collect(),
            sums: vec![[0.0; 4]; SIZE * SIZE],
            counts: vec![0.0; SIZE * SIZE],
            across: Vec::new(),
        }
    }

    pub fn row(&mut self, y: usize, pixels: impl Iterator<Item = Color>) {
        let from_middle = [self.part.left as f64 + 0.5 - self.middle[0], (self.part.top + y) as f64 + 0.5 - self.middle[1]];
        let on_screen = |i: usize| {
            let place = (from_middle[0] * self.axes[0][i] + from_middle[1] * self.axes[1][i]) / self.step + HALF + self.moved[i];
            (place, self.axes[0][i] / self.step)
        };
        let ((x, right), (y, down)) = (on_screen(0), on_screen(1));
        let reach = f64::from(self.reach);
        let seen = [(x, right), (y, down)].map(|(at, slope)| near_screen(at, slope, reach));
        let (first, end) = (seen[0].start.max(seen[1].start), seen[0].end.min(seen[1].end).min(self.part.width));
        for (i, pixel) in pixels.enumerate().take(end).skip(first) {
            self.spread([(x + right * i as f64) as f32, (y + down * i as f64) as f32], pixel);
        }
    }

    fn spread(&mut self, at: [f32; 2], pixel: Color) {
        let fine = FINE as f32 / self.reach;
        // The pixels of the screen whose middles are within reach.
        let near = |at: f32| {
            let (low, high) = (at - self.reach - 0.5, at + self.reach - 0.5);
            let first = if low < 0.0 { 0 } else { low as usize + 1 };
            first..if high < 0.0 { 0 } else { (high as usize + 1).min(SIZE) }
        };
        let weight =
            |filter: &[f32], to: usize, at: f32| filter.get(((to as f32 + 0.5 - at).abs() * fine + 0.5) as usize).copied().unwrap_or(0.0);
        let (columns, rows) = (near(at[0]), near(at[1]));
        if columns.is_empty() {
            return;
        }
        self.across.clear();
        self.across.extend(columns.clone().map(|x| weight(&self.filter, x, at[0])));
        for y in rows {
            let down = weight(&self.filter, y, at[1]);
            let row = y * SIZE + columns.start..y * SIZE + columns.end;
            for ((sum, count), across) in self.sums[row.clone()].iter_mut().zip(&mut self.counts[row]).zip(&self.across) {
                add(sum, &pixel, across * down);
                *count += across * down;
            }
        }
    }

    pub fn take(&mut self) -> Vec<Pixel> {
        let divided = |(sum, count): (&mut Color, &mut f32)| {
            let (sum, count) = (std::mem::take(sum), std::mem::take(count));
            // Next to nothing: more than half a pixel beside the picture. It must not make a frame look as if one could see through it.
            if count < 0.01 { [0, 0, 0, 255] } else { rounded(sum.map(|value| value / count)) }
        };
        self.sums.iter_mut().zip(&mut self.counts).map(divided).collect()
    }

    /// How much of each pixel of the screen the picture covers, from 0 to 1.
    pub fn cover(&self) -> Vec<f32> {
        let pixel = |i: usize| {
            let from_middle = [(i % SIZE) as f64 + 0.5 - HALF - self.moved[0], (i / SIZE) as f64 + 0.5 - HALF - self.moved[1]];
            // The distance to the nearer of two opposite edges.
            let inside = |axis: usize| {
                let at = dot(from_middle, self.axes[axis]) + self.middle[axis] / self.step;
                (at.min(self.size[axis] / self.step - at) + 0.5).clamp(0.0, 1.0)
            };
            (inside(0) * inside(1)) as f32
        };
        (0..SIZE * SIZE).map(pixel).collect()
    }
}

/// Which pixels of a row can be seen, if the first is at `at` and each following one is `slope` further.
fn near_screen(at: f64, slope: f64, reach: f64) -> Range<usize> {
    let (low, high) = (-reach, SIZE as f64 + reach);
    if slope.abs() < 1e-9 {
        return if (low..high).contains(&at) { 0..usize::MAX } else { 0..0 };
    }
    let (a, b) = ((low - at) / slope, (high - at) / slope);
    a.min(b).max(0.0) as usize..(a.max(b) + 1.0).max(0.0) as usize
}
