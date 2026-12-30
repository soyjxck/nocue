// SPDX-License-Identifier: GPL-3.0-or-later
use std::ops::Range;

use nocue_core::screen::SCREEN_SIZE as SIZE;

use super::placing::{Color, HALF};
use crate::canvas::Pixel;

/// Scales a picture that is not slanted.
///
/// The filter is Catmull-Rom, widened when the picture shrinks. Without that, fine detail turns into patterns that shimmer in an
/// animation.
pub struct Scaler {
    across: Vec<Share>,
    /// For every row of the original, which rows of the result it goes into and how much it counts there.
    rows: Vec<Vec<(usize, f32)>>,
    source: Vec<Color>,
    line: Vec<Color>,
    sums: Vec<Color>,
}

/// For one pixel of the screen, where in the original its pixels begin and how much each of them counts.
type Share = (usize, Vec<f32>);

/// How a picture lies in one direction.
pub struct Axis {
    /// The pixels of the picture that are needed.
    pub first: usize,
    pub count: usize,
    /// For every pixel of the screen, counted from `first`. Empty where there is nothing of the picture.
    shares: Vec<Share>,
    /// How much of each pixel of the screen the picture covers, from 0 to 1.
    pub cover: Vec<f32>,
}

impl Axis {
    /// `long` is the length of the picture and `limits` what may be used of it. `middle` is the place in it that would lie in the middle of the
    /// screen, but it is `moved` from there. `step` is how many pixels of the picture there are for each of the screen.
    pub fn new(long: usize, limits: Range<usize>, middle: f64, step: f64, moved: f64) -> Self {
        let place = |i: usize| middle + (i as f64 + 0.5 - HALF - moved) * step - 0.5;
        let reach = 2.0 * step.max(1.0);
        let within = |at: f64| (at.max(limits.start as f64) as usize).min(limits.end - 1);
        let (first, last) = (within(place(0) - reach), within(place(SIZE - 1) + reach + 1.0));
        let count = last - first + 1;

        // From where to where the picture reaches on the screen.
        let (begin, end) = (HALF + moved - middle / step, HALF + moved + (long as f64 - middle) / step);
        let cover = |i: usize| ((i as f64 + 1.0).min(end) - (i as f64).max(begin)).clamp(0.0, 1.0) as f32;
        let cover: Vec<f32> = (0..SIZE).map(cover).collect();

        // Counted from the first pixel, the numbers are small enough for the precision there is.
        let shift = ((middle - first as f64) / step - HALF - moved) as f32;
        let step = step as f32;
        let share = |(i, cover): (usize, &f32)| match cover {
            0.0 => (0, Vec::new()),
            _ => share((i as f32 + 0.5 + shift) * step - 0.5, step.max(1.0), count),
        };
        let shares = cover.iter().enumerate().map(share).collect();
        Self { first, count, shares, cover }
    }
}

impl Scaler {
    pub fn new(across: Axis, down: Axis) -> Self {
        let mut rows = vec![Vec::new(); down.count];
        for (to, (first, weights)) in down.shares.iter().enumerate() {
            for (row, weight) in rows[*first..].iter_mut().zip(weights) {
                row.push((to, *weight));
            }
        }
        let source = Vec::with_capacity(across.count);
        Self { across: across.shares, rows, source, line: vec![[0.0; 4]; SIZE], sums: vec![[0.0; 4]; SIZE * SIZE] }
    }

    pub fn row(&mut self, y: usize, pixels: impl Iterator<Item = Color>) {
        self.source.clear();
        self.source.extend(pixels);
        for (sum, (first, weights)) in self.line.iter_mut().zip(&self.across) {
            *sum = [0.0; 4];
            for (pixel, weight) in self.source.iter().skip(*first).zip(weights) {
                add(sum, pixel, *weight);
            }
        }
        for (to, weight) in self.rows.get(y).into_iter().flatten() {
            for (sum, pixel) in self.sums[to * SIZE..].iter_mut().zip(&self.line) {
                add(sum, pixel, *weight);
            }
        }
    }

    pub fn take(&mut self) -> Vec<Pixel> {
        self.sums.iter_mut().map(|sum| rounded(std::mem::take(sum))).collect()
    }
}

/// The filter overshoots at sharp edges: this keeps alpha in range and colour within alpha.
pub fn rounded(sum: Color) -> Pixel {
    let alpha = sum[3].clamp(0.0, 255.0);
    let part = |v: f32| (v.clamp(0.0, alpha) + 0.5) as u8;
    [part(sum[0]), part(sum[1]), part(sum[2]), (alpha + 0.5) as u8]
}

/// Which pixels of the original make up one of the result, and how much each of them counts. Beyond the ends the last ones go on.
fn share(middle: f32, wide: f32, count: usize) -> Share {
    let first = (middle - 2.0 * wide).ceil().max(0.0) as usize;
    let last = ((middle + 2.0 * wide) as usize).min(count - 1);
    let mut weights: Vec<f32> = (first..=last).map(|at| catmull_rom((at as f32 - middle) / wide)).collect();
    let sum: f32 = weights.iter().sum();
    if sum < 0.01 {
        // Half a pixel beside the picture there is as good as nothing left to go by.
        return ((middle.max(0.0) as usize).min(count - 1), vec![1.0]);
    }
    weights.iter_mut().for_each(|weight| *weight /= sum);
    // At its own size this leaves every pixel exactly as it was, and is much faster.
    let counts = |weight: &f32| weight.abs() > 1e-6;
    let begin = weights.iter().position(counts).unwrap_or(0);
    let end = weights.iter().rposition(counts).map_or(0, |last| last + 1);
    (first + begin, weights[begin..end].to_vec())
}

pub fn add(sum: &mut Color, pixel: &Color, weight: f32) {
    for (sum, value) in sum.iter_mut().zip(pixel) {
        *sum += value * weight;
    }
}

pub fn catmull_rom(x: f32) -> f32 {
    let x = x.abs();
    if x < 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
    } else {
        0.0
    }
}
