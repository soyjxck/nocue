// SPDX-License-Identifier: GPL-3.0-or-later
//! Faces made of parts: the designs that come with noCUE, the user's own, and those out of files.
//!
//! `compose` turns a design and the readings of one moment into parts that hold everything that decides how they look. Equal parts look the
//! same, so nothing is drawn that has not changed.
mod bar;
mod built_in;
pub mod compose;
mod graph;
mod ground;
mod hands;
mod liquid;
mod ring;
mod written;

use nocue_core::color::Rgb;

pub use self::{
    bar::Bar,
    built_in::designs,
    compose::{Composer, Memory},
    graph::Graph,
    ground::Ground,
    hands::Hands,
    liquid::Liquid,
    ring::Ring,
    written::{Number, Stamps, Style, Words},
};
use crate::{
    canvas::{Canvas, Pixel},
    scene::Picture,
    shade,
};

/// Whatever moves by itself begins again after so many frames, so that they can be kept: six seconds at 30 frames a second.
pub const LOOP: u16 = 180;

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Number(Number),
    Words(Words),
    Ring(Ring),
    Bar(Bar),
    Liquid(Liquid),
    Graph(Graph),
    Hands(Hands),
}

impl Part {
    pub fn is_moving(&self) -> bool {
        match self {
            Part::Ring(ring) => ring.motion > 0,
            Part::Liquid(liquid) => liquid.motion > 0 && liquid.level.is_some(),
            _ => false,
        }
    }

    /// `phase` is the frame of a movement, out of `LOOP`.
    pub fn draw(&self, canvas: &mut Canvas, stamps: &mut Stamps, phase: u16) {
        match self {
            Part::Number(number) => number.draw(canvas, stamps),
            Part::Words(words) => words.draw(canvas, stamps),
            Part::Ring(ring) => ring.draw(canvas, phase),
            Part::Bar(bar) => bar.draw(canvas),
            Part::Liquid(liquid) => liquid.draw(canvas, phase),
            Part::Graph(graph) => graph.draw(canvas),
            Part::Hands(hands) => hands.draw(canvas),
        }
    }
}

/// Keeps the ground and all parts up to the first one that changed the last time, so that only the rest has to be drawn again.
#[derive(Default)]
pub struct Layers {
    ground: Option<(Ground, Option<Picture>)>,
    /// What is on `pixels`, besides the ground.
    kept: Vec<Part>,
    pixels: Vec<Pixel>,
    last: Vec<Part>,
}

impl Layers {
    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        stamps: &mut Stamps,
        ground: (&Ground, &Option<Picture>, Option<&[Pixel]>),
        parts: &[Part],
        phase: u16,
    ) {
        let (ground, picture, pixels) = ground;
        let is_ground = self.ground.as_ref().is_some_and(|(g, p)| g == ground && p == picture);
        let begin = if is_ground && parts.starts_with(&self.kept) {
            canvas.pixels.copy_from_slice(&self.pixels);
            self.kept.len()
        } else {
            ground.draw(canvas, pixels);
            self.ground = Some((ground.clone(), picture.clone()));
            self.kept.clear();
            self.pixels.clone_from(&canvas.pixels);
            0
        };
        let steady = parts.iter().zip(&self.last).take_while(|(new, old)| new == old && !new.is_moving()).count();
        for (i, part) in parts.iter().enumerate().skip(begin) {
            if i == steady && i > self.kept.len() {
                self.kept = parts[..i].to_vec();
                self.pixels.clone_from(&canvas.pixels);
            }
            part.draw(canvas, stamps, phase);
        }
        self.last = parts.to_vec();
    }
}

/// Colours from one end to the other, worked out once for many pixels.
pub struct Ramp(Vec<Rgb>);

impl Ramp {
    pub fn new(colors: &[Rgb]) -> Self {
        const STEPS: usize = 128;
        let pairs = colors.len().saturating_sub(1);
        if pairs == 0 {
            return Self(vec![colors.first().copied().unwrap_or_default()]);
        }
        let color = |i: usize| {
            let at = i as f64 / STEPS as f64 * pairs as f64;
            let pair = (at as usize).min(pairs - 1);
            shade::mix(colors[pair], colors[pair + 1], at - pair as f64)
        };
        Self((0..=STEPS).map(color).collect())
    }

    /// From 0 to 1.
    pub fn at(&self, part: f32) -> Rgb {
        let last = self.0.len() - 1;
        self.0[((part * last as f32 + 0.5) as usize).min(last)]
    }
}

/// How far a point is from the edge of a box around the middle, negative inside. Both coordinates are positive.
pub fn rounded_box(x: f32, y: f32, half_x: f32, half_y: f32, corner: f32) -> f32 {
    let corner = corner.min(half_x).min(half_y).max(0.0);
    let (dx, dy) = (x - half_x + corner, y - half_y + corner);
    let (out_x, out_y) = (dx.max(0.0), dy.max(0.0));
    dx.max(dy).min(0.0) + (out_x * out_x + out_y * out_y).sqrt() - corner
}
