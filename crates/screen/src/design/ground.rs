// SPDX-License-Identifier: GPL-3.0-or-later
use nocue_core::{
    color::Rgb,
    screen::{Gradient, Pattern},
};

use crate::{
    canvas::{Canvas, FROM_MIDDLE, MIDDLE, Pixel, blend, rows_mut},
    media::over,
    shade,
};

/// What is behind everything else.
#[derive(Clone, Debug, PartialEq)]
pub struct Ground {
    pub color: Rgb,
    pub second: Rgb,
    pub gradient: Gradient,
    pub pattern: Pattern,
    /// For the lines of a grid and for dots.
    pub line: Rgb,
    /// How much of a picture is left, from 0 to 1.
    pub light: f32,
}

impl Ground {
    pub fn draw(&self, canvas: &mut Canvas, picture: Option<&[Pixel]>) {
        match self.gradient {
            Gradient::None => canvas.fill(self.color),
            Gradient::Down => canvas.shade_down(self.color, shade::mix(self.color, self.second, 0.5), self.second),
            Gradient::Round => canvas.shade_round(self.color, self.second),
        }
        if let Some(picture) = picture {
            let light = (self.light * 256.0) as u32;
            for (pixel, above) in canvas.pixels.iter_mut().zip(picture) {
                *pixel = over(*above, *pixel);
                if light < 256 {
                    for value in &mut pixel[..3] {
                        *value = ((u32::from(*value) * light) >> 8) as u8;
                    }
                }
            }
        }
        match self.pattern {
            Pattern::None => {}
            Pattern::Lines => {
                for (y, row) in rows_mut(&mut canvas.pixels).enumerate() {
                    // Two of four rows are darker, one of them only a little.
                    let left = [256, 256, 205, 154][y % 4];
                    if left < 256 {
                        row.iter_mut().for_each(|pixel| pixel[..3].iter_mut().for_each(|v| *v = ((u32::from(*v) * left) >> 8) as u8));
                    }
                }
            }
            Pattern::Grid | Pattern::Dots => {
                let (step, radius) = if self.pattern == Pattern::Grid { (40.0, 0.75) } else { (24.0, 1.6) };
                // How far each column, or row, is from the next line. One goes through the middle.
                let away = FROM_MIDDLE.map(|at| (at - (at / step).round() * step).abs());
                for (y, row) in rows_mut(&mut canvas.pixels).enumerate() {
                    for (x, pixel) in row.iter_mut().enumerate() {
                        let distance = if self.pattern == Pattern::Grid {
                            away[x].min(away[y])
                        } else {
                            (away[x] * away[x] + away[y] * away[y]).sqrt()
                        };
                        let cover = radius + 0.5 - distance;
                        if cover > 0.0 {
                            // Fades towards the rim.
                            let from_middle = (FROM_MIDDLE[x] * FROM_MIDDLE[x] + FROM_MIDDLE[y] * FROM_MIDDLE[y]).sqrt() / MIDDLE;
                            blend(pixel, self.line, cover.min(1.0) * (1.1 - from_middle).clamp(0.0, 1.0));
                        }
                    }
                }
            }
        }
    }
}
