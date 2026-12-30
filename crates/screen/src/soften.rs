// SPDX-License-Identifier: GPL-3.0-or-later
//! Blurs and shades a picture behind a reading, so that neither bright nor busy parts get in its way.
use nocue_core::{color::Rgb, screen::SCREEN_SIZE as SIZE};

use crate::{
    canvas::{Canvas, rows, rows_mut},
    palette::SHADE_LEFT,
};

/// Between these two rows it goes from nothing to all of it.
const TOP: usize = 242;
const FULL: usize = 345;

/// Blurred things are worked out at a quarter of the size and enlarged: nobody can see the difference.
const QUARTER: usize = SIZE / 4;
const FIRST: usize = TOP / 4 - 8;
const ROWS: usize = QUARTER - FIRST;

type Color = [f32; 3];

pub fn soften(canvas: &mut Canvas, tone: Rgb) {
    let small = blur(&shrink(canvas));
    let tone = [tone.r, tone.g, tone.b].map(f32::from);
    // For every column, the one of the small picture to its left, and how far it is on the way to the next one.
    let columns: [(usize, f32); SIZE] = std::array::from_fn(|x| place(x, 0));
    for (y, row) in rows_mut(&mut canvas.pixels).enumerate().skip(TOP) {
        let soft = rise((y as f32 + 0.5 - TOP as f32) / (FULL - TOP) as f32);
        let shade = soft * (1.0 - SHADE_LEFT) as f32;
        let (upper, part) = place(y, FIRST);
        let lower = (upper + 1).min(ROWS - 1);
        let line: [Color; QUARTER] = std::array::from_fn(|x| mixed(small[upper * QUARTER + x], small[lower * QUARTER + x], part));
        for (pixel, (left, part)) in row.iter_mut().zip(columns) {
            let blurred = mixed(line[left], line[(left + 1).min(QUARTER - 1)], part);
            for (i, value) in pixel.iter_mut().take(3).enumerate() {
                let mild = f32::from(*value) + (blurred[i] - f32::from(*value)) * soft;
                *value = (mild + (tone[i] - mild) * shade + 0.5) as u8;
            }
        }
    }
}

fn place(at: usize, first: usize) -> (usize, f32) {
    let at = ((at as f32 + 0.5) / 4.0 - 0.5 - first as f32).max(0.0);
    (at as usize, at.fract())
}

/// Starts and ends gently, so that no edge shows.
fn rise(at: f32) -> f32 {
    const CURVE: [f32; 8] = [0.0, 0.04, 0.16, 0.35, 0.6, 0.82, 0.95, 1.0];
    let at = at.clamp(0.0, 1.0) * 7.0;
    let step = (at as usize).min(6);
    CURVE[step] + (CURVE[step + 1] - CURVE[step]) * (at - step as f32)
}

fn mixed(a: Color, b: Color, part: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part)
}

/// The lower part of the picture, four pixels by four at a time.
fn shrink(canvas: &Canvas) -> Vec<Color> {
    let mut small = vec![[0.0; 3]; QUARTER * ROWS];
    for (y, row) in rows(&canvas.pixels).skip(FIRST * 4).enumerate() {
        for (sum, four) in small[y / 4 * QUARTER..].iter_mut().zip(row.as_chunks::<4>().0) {
            for pixel in four {
                for i in 0..3 {
                    sum[i] += f32::from(pixel[i]) / 16.0;
                }
            }
        }
    }
    small
}

/// Across and then down, with a bell curve 9 pixels wide on the full picture. Beyond the edges the last pixel goes on.
fn blur(small: &[Color]) -> Vec<Color> {
    const REACH: usize = 6;
    let bell: [f32; REACH + 1] = std::array::from_fn(|i| (-(i as f32 / 2.25).powi(2) / 2.0).exp());
    let sum = bell[0] + 2.0 * bell[1..].iter().sum::<f32>();
    let pass = |from: &[Color], line: usize, step: usize, count: usize, to: &mut Vec<Color>| {
        for i in 0..count {
            let mut color = [0.0; 3];
            for (reach, weight) in bell.iter().enumerate() {
                for at in [i.saturating_sub(reach), (i + reach).min(count - 1)] {
                    let weight = if reach == 0 { weight / 2.0 } else { *weight } / sum;
                    let pixel = from[line + at * step];
                    for c in 0..3 {
                        color[c] += pixel[c] * weight;
                    }
                }
            }
            to[line + i * step] = color;
        }
    };
    let mut across = small.to_vec();
    for y in 0..ROWS {
        pass(small, y * QUARTER, 1, QUARTER, &mut across);
    }
    let mut both = across.clone();
    for x in 0..QUARTER {
        pass(&across, x, QUARTER, ROWS, &mut both);
    }
    both
}
