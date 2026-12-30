// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::screen::{Framing, SCREEN_SIZE as SIZE};

use super::{
    scaler::{Axis, Scaler},
    slanted::Slanted,
};
use crate::canvas::{MIDDLE, Pixel};

/// Premultiplied, from 0 to 255.
pub type Color = [f32; 4];

/// Across and down.
pub type Vector = [f64; 2];

pub const HALF: f64 = SIZE as f64 / 2.0;

/// A piece of a picture as it is stored. Never empty.
#[derive(Clone, Copy)]
pub struct Part {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
}

/// Brings a picture onto the screen, upright and as the user wants it. It takes one row at a time, so the original never has to be in memory
/// as a whole, and scales it only once.
pub struct Placer {
    way: Way,
    /// What is left to do after that, as in Exif.
    turn: u8,
    /// How much of each pixel of the screen the picture covers. Empty when it is all of it.
    cover: Vec<u8>,
    /// Whether it covers everything that can be seen, which is a circle.
    pub is_covering: bool,
}

enum Way {
    Straight(Scaler),
    Slanted(Slanted),
}

/// Where the axes of a stored picture point when it is upright, for each of the orientations in Exif.
const AXES: [[Vector; 2]; 8] = [
    [[1.0, 0.0], [0.0, 1.0]],
    [[-1.0, 0.0], [0.0, 1.0]],
    [[-1.0, 0.0], [0.0, -1.0]],
    [[1.0, 0.0], [0.0, -1.0]],
    [[0.0, 1.0], [1.0, 0.0]],
    [[0.0, 1.0], [-1.0, 0.0]],
    [[0.0, -1.0], [-1.0, 0.0]],
    [[0.0, -1.0], [1.0, 0.0]],
];

impl Placer {
    /// And the part of the stored picture that it needs, row by row.
    pub fn new(width: usize, height: usize, upright: u8, framing: Framing) -> (Self, Part) {
        let framing = framing.within_limits();
        let side = width.min(height);
        // The usual square consists of whole pixels, and nothing beside it counts, not even for the pixels at its edge.
        let usual = |long: usize| (framing == Framing::default()).then_some((long - side) / 2);
        let middle = [width, height].map(|long| usual(long).map_or(long as f64 / 2.0, |start| start as f64 + side as f64 / 2.0));
        // Pixels of the picture for each of the screen.
        let step = side as f64 * 100.0 / (SIZE as f64 * f64::from(framing.zoom));
        let axes = AXES[usize::from(upright.clamp(1, 8)) - 1].map(|axis| turned(axis, framing.turn));
        let moved = [f64::from(framing.x), f64::from(framing.y)];

        let (way, turn, cover, part) = match AXES.iter().position(|upright| *upright == axes) {
            Some(turn) => {
                let axis = |i: usize, long: usize| {
                    let limits = usual(long).map_or(0..long, |start| start..start + side);
                    Axis::new(long, limits, middle[i], step, dot(moved, axes[i]))
                };
                let (across, down) = (axis(0, width), axis(1, height));
                let part = Part { left: across.first, top: down.first, width: across.count, height: down.count };
                let cover = down.cover.iter().flat_map(|y| across.cover.iter().map(move |x| x * y)).collect::<Vec<f32>>();
                (Way::Straight(Scaler::new(across, down)), turn as u8 + 1, cover, part)
            }
            None => {
                let slanted = Slanted::new([width, height], middle, step, axes, moved);
                let (part, cover) = (slanted.part, slanted.cover());
                (Way::Slanted(slanted), 1, cover, part)
            }
        };
        let mut cover = turned_upright(cover.into_iter().map(|part| (part * 255.0 + 0.5) as u8).collect(), turn);
        let is_seen = |i: usize| {
            let (dx, dy) = ((i % SIZE) as f32 + 0.5 - MIDDLE, (i / SIZE) as f32 + 0.5 - MIDDLE);
            dx * dx + dy * dy < (MIDDLE - 0.5) * (MIDDLE - 0.5)
        };
        let is_covering = cover.iter().enumerate().all(|(i, cover)| *cover == 255 || !is_seen(i));
        if cover.iter().all(|cover| *cover == 255) {
            cover = Vec::new();
        }
        (Self { way, turn, cover, is_covering }, part)
    }

    /// One row of the part, with all its pixels.
    pub fn row(&mut self, y: usize, pixels: impl Iterator<Item = Color>) {
        match &mut self.way {
            Way::Straight(scaler) => scaler.row(y, pixels),
            Way::Slanted(slanted) => slanted.row(y, pixels),
        }
    }

    /// The result, after which the next picture of the same size can begin. Black where the picture does not reach: `cut` is for that.
    pub fn take(&mut self) -> Vec<Pixel> {
        let pixels = match &mut self.way {
            Way::Straight(scaler) => scaler.take(),
            Way::Slanted(slanted) => slanted.take(),
        };
        let mut pixels = turned_upright(pixels, self.turn);
        for (pixel, _) in pixels.iter_mut().zip(&self.cover).filter(|(_, cover)| **cover == 0) {
            *pixel = [0, 0, 0, 255];
        }
        pixels
    }

    /// Takes away what the picture does not cover. The corners stay if that is all there is: nobody sees them.
    pub fn cut(&self, pixels: &mut [Pixel]) {
        if !self.is_covering {
            for (pixel, cover) in pixels.iter_mut().zip(&self.cover) {
                *pixel = pixel.map(|value| ((u32::from(value) * u32::from(*cover) + 127) / 255) as u8);
            }
        }
    }

    /// For pictures that are stored without it.
    pub fn mask(&self) -> Option<Vec<u8>> {
        (!self.is_covering).then(|| self.cover.clone())
    }
}

/// Clockwise.
fn turned([x, y]: Vector, degrees: u16) -> Vector {
    let (sin, cos) = match degrees {
        // Exactly, so that these are not slanted.
        0 => (0.0, 1.0),
        90 => (1.0, 0.0),
        180 => (0.0, -1.0),
        270 => (-1.0, 0.0),
        _ => f64::from(degrees).to_radians().sin_cos(),
    };
    [x * cos - y * sin, x * sin + y * cos]
}

pub fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn turned_upright<T: Copy>(pixels: Vec<T>, orientation: u8) -> Vec<T> {
    if orientation <= 1 {
        return pixels;
    }
    let last = SIZE - 1;
    let from = |x: usize, y: usize| match orientation {
        2 => (last - x, y),
        3 => (last - x, last - y),
        4 => (x, last - y),
        5 => (y, x),
        6 => (y, last - x),
        7 => (last - y, last - x),
        _ => (last - y, x),
    };
    let pixel = |i: usize| {
        let (x, y) = from(i % SIZE, i / SIZE);
        pixels[y * SIZE + x]
    };
    (0..pixels.len()).map(pixel).collect()
}
