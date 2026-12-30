// SPDX-License-Identifier: GPL-3.0-or-later
//! An opaque square picture and the few shapes the faces are made of.
//!
//! Everything here is a disc, a ring or a thick line. How much of a pixel such a shape covers follows from the distance between the
//! pixel and the shape's edge, which is smoother than sampling and needs no paths.
use nocue_core::{color::Rgb, screen::SCREEN_SIZE as SIZE};

pub type Pixel = [u8; 4];
pub type Point = [f32; 2];

pub const MIDDLE: f32 = SIZE as f32 / 2.0;

/// How far each column, or row, is from the middle of the screen. A table, because the compiler can work on several of these at once,
/// but not on indexes that have to be converted first.
pub const FROM_MIDDLE: [f32; SIZE] = {
    let mut table = [0.0; SIZE];
    let mut i = 0;
    while i < SIZE {
        table[i] = i as f32 + 0.5 - MIDDLE;
        i += 1;
    }
    table
};

pub struct Canvas {
    pub pixels: Vec<Pixel>,
}

impl Canvas {
    pub fn new() -> Self {
        Self { pixels: vec![[0, 0, 0, 255]; SIZE * SIZE] }
    }

    pub fn fill(&mut self, color: Rgb) {
        self.pixels.fill(opaque(color));
    }

    /// From one colour in the middle to another at the rim.
    pub fn shade_round(&mut self, middle: Rgb, rim: Rgb) {
        const STEPS: f32 = 4.0;
        let ramp: [_; SIZE * 3] = std::array::from_fn(|i| fine(middle, rim, (i as f32 / STEPS / MIDDLE).min(1.0)));
        let mut steps = [0i32; SIZE];
        for (y, row) in rows_mut(&mut self.pixels).enumerate() {
            let dy = FROM_MIDDLE[y];
            for (step, dx) in steps.iter_mut().zip(FROM_MIDDLE) {
                *step = ((dx * dx + dy * dy).sqrt() * STEPS) as i32;
            }
            for (x, (pixel, step)) in row.iter_mut().zip(steps).enumerate() {
                *pixel = dithered(ramp[step as usize], x, y);
            }
        }
    }

    /// From the top through the middle to the bottom.
    pub fn shade_down(&mut self, top: Rgb, middle: Rgb, bottom: Rgb) {
        for (y, row) in rows_mut(&mut self.pixels).enumerate() {
            let at = (y as f32 + 0.5) / MIDDLE;
            let color = if at < 1.0 { fine(top, middle, at) } else { fine(middle, bottom, at - 1.0) };
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = dithered(color, x, y);
            }
        }
    }

    pub fn disc(&mut self, at: Point, radius: f32, color: Rgb) {
        self.line(at, at, radius * 2.0, color);
    }

    pub fn ring(&mut self, at: Point, radius: f32, width: f32, color: Rgb) {
        self.shape(at, at, radius + width / 2.0, color, |p| (length(p, at) - radius).abs() - width / 2.0);
    }

    /// A thick line with round ends.
    pub fn line(&mut self, from: Point, to: Point, width: f32, color: Rgb) {
        let along = [to[0] - from[0], to[1] - from[1]];
        let square = along[0] * along[0] + along[1] * along[1];
        self.shape(from, to, width / 2.0, color, |p| {
            let part = if square > 0.0 { ((p[0] - from[0]) * along[0] + (p[1] - from[1]) * along[1]) / square } else { 0.0 };
            let part = part.clamp(0.0, 1.0);
            length(p, [from[0] + along[0] * part, from[1] + along[1] * part]) - width / 2.0
        });
    }

    pub fn bar(&mut self, middle: Point, width: f32, height: f32, color: Rgb) {
        let reach = width.max(height) / 2.0;
        self.shape(middle, middle, reach, color, |p| ((p[0] - middle[0]).abs() - width / 2.0).max((p[1] - middle[1]).abs() - height / 2.0));
    }

    /// `distance` is from a point to the edge of the shape: negative inside. The shape lies within `reach` of the box around two points.
    fn shape(&mut self, a: Point, b: Point, reach: f32, color: Rgb, distance: impl Fn(Point) -> f32) {
        let span = |a: f32, b: f32| {
            let (low, high) = (a.min(b) - reach - 1.0, a.max(b) + reach + 1.0);
            low.max(0.0) as usize..(high.max(0.0) as usize + 1).min(SIZE)
        };
        for y in span(a[1], b[1]) {
            for x in span(a[0], b[0]) {
                let cover = 0.5 - distance([x as f32 + 0.5, y as f32 + 0.5]);
                if cover > 0.0 {
                    blend(&mut self.pixels[y * SIZE + x], color, cover);
                }
            }
        }
    }
}

/// The rows of a picture that is as wide as the screen.
pub fn rows(pixels: &[Pixel]) -> impl Iterator<Item = &[Pixel; SIZE]> {
    pixels.as_chunks().0.iter()
}

pub fn rows_mut(pixels: &mut [Pixel]) -> impl Iterator<Item = &mut [Pixel; SIZE]> {
    pixels.as_chunks_mut().0.iter_mut()
}

pub fn opaque(c: Rgb) -> Pixel {
    [c.r, c.g, c.b, 255]
}

/// Puts a colour over a pixel. `cover` is how much of the pixel it takes: 1 or more is all of it.
pub fn blend(pixel: &mut Pixel, color: Rgb, cover: f32) {
    let part = (cover.min(1.0) * 256.0 + 0.5) as u32;
    for (below, above) in pixel.iter_mut().zip([color.r, color.g, color.b]) {
        *below = ((u32::from(*below) * (256 - part) + u32::from(above) * part + 128) >> 8) as u8;
    }
}

fn length(a: Point, b: Point) -> f32 {
    ((a[0] - b[0]) * (a[0] - b[0]) + (a[1] - b[1]) * (a[1] - b[1])).sqrt()
}

/// A mix of two colours in 256ths of a step.
fn fine(from: Rgb, to: Rgb, amount: f32) -> [u16; 3] {
    let part = |a: u8, b: u8| ((f32::from(a) + (f32::from(b) - f32::from(a)) * amount) * 256.0) as u16;
    [part(from.r, to.r), part(from.g, to.g), part(from.b, to.b)]
}

/// Dark gradients have only a few steps, whose edges would show as rings. Mixing neighbouring steps in a fine pattern hides them.
fn dithered(color: [u16; 3], x: usize, y: usize) -> Pixel {
    const PATTERN: [[u16; 4]; 4] = [[8, 136, 40, 168], [200, 72, 232, 104], [56, 184, 24, 152], [248, 120, 216, 88]];
    let lift = PATTERN[y & 3][x & 3];
    let part = |v: u16| (v.saturating_add(lift) >> 8) as u8;
    [part(color[0]), part(color[1]), part(color[2]), 255]
}
