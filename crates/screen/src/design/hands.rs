// SPDX-License-Identifier: GPL-3.0-or-later
use std::f32::consts::TAU;

use nocue_core::color::Rgb;

use crate::canvas::{Canvas, MIDDLE};

/// The hands of a clock, and the marks for the hours.
#[derive(Clone, Debug, PartialEq)]
pub struct Hands {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub thickness: f32,
    pub color: Rgb,
    /// Of the hand for the seconds.
    pub second_color: Rgb,
    pub mark_color: Rgb,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl Hands {
    pub fn draw(&self, canvas: &mut Canvas) {
        let middle = [MIDDLE + self.x, MIDDLE + self.y];
        let mut hand = |turn: f32, from: f32, to: f32, width: f32, color: Rgb| {
            let (sin, cos) = (turn * TAU).sin_cos();
            let at = |part: f32| [middle[0] + sin * part * self.radius, middle[1] - cos * part * self.radius];
            canvas.line(at(from), at(to), width, color);
        };
        for hour in 0..12u8 {
            let (from, width) = if hour % 3 == 0 { (0.86, 0.5) } else { (0.92, 0.3) };
            hand(f32::from(hour) / 12.0, from, 0.98, self.thickness * width, self.mark_color);
        }
        let (second, minute) = (f32::from(self.second) / 60.0, f32::from(self.minute));
        hand((f32::from(self.hour % 12) + minute / 60.0) / 12.0, 0.0, 0.52, self.thickness, self.color);
        hand((minute + second) / 60.0, 0.0, 0.80, self.thickness * 0.7, self.color);
        hand(second, -0.16, 0.88, (self.thickness * 0.25).max(2.0), self.second_color);
        canvas.disc(middle, self.thickness * 0.75, self.second_color);
    }
}
