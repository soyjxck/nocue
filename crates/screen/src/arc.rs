// SPDX-License-Identifier: GPL-3.0-or-later
//! The arc of a dial: its track, and the part filled by a reading, with the light it throws on what is around it.
use std::f32::consts::{PI, TAU};

use nocue_core::{color::Rgb, screen::SCREEN_SIZE as SIZE};

use crate::{
    canvas::{Canvas, FROM_MIDDLE, MIDDLE, Pixel, Point, blend, rows_mut},
    palette::Palette,
    shade,
};

/// Around a point, starting at `from` degrees clockwise from 3 o'clock.
pub struct Arc {
    pub middle: Point,
    pub radius: f32,
    pub width: f32,
    pub from: f32,
    /// In degrees, clockwise. A negative one fills the other way.
    pub sweep: f32,
}

impl Arc {
    pub fn track(&self, canvas: &mut Canvas, color: Rgb) {
        let line = Line::new(self, 1.0);
        around(canvas, self.middle, self.radius, self.width / 2.0 + 1.0, |pixel, place| {
            let cover = self.width / 2.0 + 0.5 - line.distance(&place, line.along(place.turn));
            if cover > 0.0 {
                blend(pixel, color, cover);
            }
        });
    }

    /// `part` of the arc, from 0 to 1. Darker where it starts, and with a bright tip.
    pub fn fill(&self, canvas: &mut Canvas, p: &Palette, part: f32, head: Rgb) {
        const COLORS: usize = 128;
        let line = Line::new(self, part);
        let tail = shade::mix(head, p.back, 0.5 * f64::from(line.turns * 6.0).min(1.0));
        let colors: Vec<Rgb> = (0..=COLORS).map(|i| shade::mix(tail, head, i as f64 / COLORS as f64)).collect();
        let round = TAU * self.radius;
        let light = Light::new(self.width, line.turns * round);
        around(canvas, self.middle, self.radius, self.width / 2.0 + Light::REACH, |pixel, place| {
            let along = line.along(place.turn);
            let Some(glow) = light.at((place.radius - self.radius).abs(), along * round) else { return };
            // First the light and then the line itself, in the same colour, so one step does for both.
            let cover = (self.width / 2.0 + 0.5 - line.distance(&place, along)).clamp(0.0, 1.0);
            let color = colors[((along / line.turns).clamp(0.0, 1.0) * COLORS as f32) as usize];
            blend(pixel, color, 1.0 - (1.0 - glow) * (1.0 - cover));
        });
        let tip = [self.middle[0] + line.ends[1][0], self.middle[1] + line.ends[1][1]];
        canvas.disc(tip, self.width * 0.2, shade::mix(head, Rgb::WHITE, 0.8));
    }
}

/// Calls `paint` for every pixel within `reach` of a circle, except in the corners of the screen, which nobody sees.
pub fn around(canvas: &mut Canvas, middle: Point, radius: f32, reach: f32, mut paint: impl FnMut(&mut Pixel, Place)) {
    let [aside, below] = middle.map(|at| at - MIDDLE);
    let is_central = aside == 0.0 && below == 0.0;
    let (inner, outer) = ((radius - reach).max(0.0), if is_central { (radius + reach).min(MIDDLE + 1.0) } else { radius + reach });
    let (mut distance, mut turn) = ([0.0; SIZE], [0.0; SIZE]);
    for (y, row) in rows_mut(&mut canvas.pixels).enumerate() {
        let dy = FROM_MIDDLE[y] - below;
        if dy.abs() > outer {
            continue;
        }
        let half = |radius: f32| (radius * radius - dy * dy).max(0.0).sqrt();
        let (far, near) = (half(outer), half(inner));
        let column = |dx: f32| (middle[0] + dx).clamp(0.0, SIZE as f32) as usize;
        // Left and right of the empty middle. Where there is none, the two halves meet.
        let left = column(-far)..column(-near);
        let right = column(near).max(left.end)..(column(far) + 1).min(SIZE);
        for part in [left, right] {
            if part.is_empty() {
                continue;
            }
            let across = &FROM_MIDDLE[part.clone()];
            // Apart from the painting, so that the compiler can do several at once.
            for ((distance, turn), at) in distance.iter_mut().zip(&mut turn).zip(across) {
                let dx = at - aside;
                *distance = (dx * dx + dy * dy).sqrt();
                *turn = turns(dx, dy);
            }
            for (((pixel, at), distance), turn) in row[part].iter_mut().zip(across).zip(&distance).zip(&turn) {
                paint(pixel, Place { at: [at - aside, dy], radius: *distance, turn: *turn });
            }
        }
    }
}

/// The middle of a pixel, seen from the middle of a circle: across and down, and as distance and direction.
pub struct Place {
    pub at: Point,
    pub radius: f32,
    pub turn: f32,
}

/// The line in the middle of the first part of an arc.
pub struct Line {
    radius: f32,
    /// Where it starts, in turns from 3 o'clock.
    from: f32,
    backwards: bool,
    pub turns: f32,
    /// Seen from the middle of the circle too.
    ends: [Point; 2],
}

impl Line {
    pub fn new(arc: &Arc, part: f32) -> Self {
        let end = |part: f32| {
            let (sin, cos) = (arc.from + arc.sweep * part).to_radians().sin_cos();
            [arc.radius * cos, arc.radius * sin]
        };
        Self {
            radius: arc.radius,
            from: (arc.from / 360.0).rem_euclid(1.0),
            backwards: arc.sweep < 0.0,
            turns: arc.sweep.abs() / 360.0 * part,
            ends: [end(0.0), end(part)],
        }
    }

    /// How far from the start a direction is, in turns along the line: negative before the start, more than `turns` beyond the end.
    pub fn along(&self, turn: f32) -> f32 {
        let turn = if self.backwards { self.from - turn } else { turn - self.from };
        let turn = if turn < 0.0 { turn + 1.0 } else { turn };
        // Where there is no line, half of the gap belongs to each end.
        if turn - self.turns > 1.0 - turn { turn - 1.0 } else { turn }
    }

    pub fn distance(&self, place: &Place, along: f32) -> f32 {
        if (0.0..=self.turns).contains(&along) {
            return (place.radius - self.radius).abs();
        }
        let end = self.ends[usize::from(along > 0.0)];
        let (dx, dy) = (place.at[0] - end[0], place.at[1] - end[1]);
        (dx * dx + dy * dy).sqrt()
    }
}

/// The direction of a point, clockwise from 3 o'clock, from 0 to 1. After Abramowitz and Stegun, formula 4.4.47: good to a
/// thousandth of a degree and much faster than `atan2`.
fn turns(x: f32, y: f32) -> f32 {
    let (a, b) = (x.abs(), y.abs());
    let z = a.min(b) / a.max(b).max(f32::MIN_POSITIVE);
    let square = z * z;
    let eighth = z * (0.159_134 + square * (-0.052_569 + square * (0.028_67 + square * (-0.013_549 + square * 0.003_316))));
    let quarter = if b > a { 0.25 - eighth } else { eighth };
    let half = if x < 0.0 { 0.5 - quarter } else { quarter };
    if y < 0.0 { 1.0 - half } else { half }
}

/// The light around a line: what blurring the line would give. The blur of a strip is the product of the blurs across and along it.
pub struct Light {
    /// By the distance from the middle of the line, far from its ends.
    across: Vec<f32>,
    /// By the distance from an end, beginning `REACH` outside.
    edge: Vec<f32>,
    /// Where the ends are, measured from the middle of the line. A round end counts as a square one of the same area.
    middle: f32,
    half: f32,
}

impl Light {
    const BLUR: f32 = 13.0;
    pub const REACH: f32 = 3.0 * Self::BLUR;
    const STRENGTH: f32 = 120.0 / 255.0;
    const STEPS: f32 = 4.0;

    pub fn new(width: f32, length: f32) -> Self {
        // How much of a blurred area lies on this side of its edge.
        let inside = |distance: f32| 0.5 + 0.5 * erf(distance / Self::BLUR / std::f32::consts::SQRT_2);
        let table = |to: f32, f: &dyn Fn(f32) -> f32| (0..=(to * Self::STEPS) as u32).map(|i| f(i as f32 / Self::STEPS)).collect();
        Self {
            across: table(width / 2.0 + Self::REACH, &|d| (inside(d + width / 2.0) - inside(d - width / 2.0)) * Self::STRENGTH),
            edge: table(2.0 * Self::REACH, &|d| inside(d - Self::REACH)),
            middle: length / 2.0,
            half: length / 2.0 + width * PI / 8.0,
        }
    }

    /// `None` where there is none.
    pub fn at(&self, across: f32, along: f32) -> Option<f32> {
        let along = (along - self.middle).abs();
        let inside = self.half - along + Self::REACH;
        if inside <= 0.0 {
            return None;
        }
        let light = *self.across.get((across * Self::STEPS + 0.5) as usize)?;
        let edge = |distance: f32| self.edge.get((distance * Self::STEPS) as usize).copied().unwrap_or(1.0);
        // Far from the ends nothing is missing. On a very short line both ends count.
        if inside >= 2.0 * Self::REACH { Some(light) } else { Some(light * (edge(inside) + edge(self.half + along + Self::REACH) - 1.0)) }
    }
}

/// Abramowitz and Stegun, formula 7.1.26.
fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let sum = t * (0.254_829_6 + t * (-0.284_496_7 + t * (1.421_413_7 + t * (-1.453_152 + t * 1.061_405_4))));
    (1.0 - sum * (-x * x).exp()).copysign(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_are_as_good_as_with_atan2() {
        for tenth in 0..3600 {
            let turn = tenth as f32 / 3600.0;
            let (sin, cos) = (turn * TAU).sin_cos();
            let off = (turns(cos * 208.0, sin * 208.0) - turn).abs();
            assert!(off.min(1.0 - off) * 360.0 < 0.002, "{turn}: off by {off}");
        }
        assert_eq!(turns(0.0, 0.0), 0.0);
    }

    #[test]
    fn light_is_strongest_at_the_line_and_fades_to_nothing() {
        for (x, known) in [(0.0, 0.0), (0.5, 0.520_500), (1.0, 0.842_701), (-2.0, -0.995_322)] {
            assert!((erf(x) - known).abs() < 1e-5, "erf({x})");
        }
        let light = Light::new(28.0, 400.0);
        let at = |across: f32, along: f32| light.at(across, along).unwrap_or(0.0);
        let across: Vec<f32> = (0..=53).map(|d| at(d as f32, 200.0)).collect();
        assert!(across.is_sorted_by(|a, b| a >= b) && across[0] > 0.3 && across[53] < 0.001, "{across:?}");
        // Half of it is left at an end, which lies a little outside because it is round, and the same at both.
        let end = 28.0 * PI / 8.0;
        assert!((at(0.0, 400.0 + end) / across[0] - 0.5).abs() < 0.02);
        assert!((at(0.0, 400.0 + end) - at(0.0, -end)).abs() < 0.01);
        assert_eq!(light.at(0.0, 460.0), None);
    }
}
