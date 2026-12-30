// SPDX-License-Identifier: GPL-3.0-or-later
//! The colours of a face: the user's own, changed only when they would be hard to see.
use nocue_core::{color::Rgb, config::ScreenConfig};

use crate::shade;

const FOR_TEXT: f64 = 4.5;
const FOR_SHAPES: f64 = 3.0;

/// How much of a picture still shows through the shade behind a reading.
pub const SHADE_LEFT: f64 = 0.36;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub back: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub track: Rgb,
    pub accent: Rgb,
    pub second: Rgb,
    pub warm: Rgb,
    pub hot: Rgb,
}

impl Palette {
    pub fn new(config: &ScreenConfig) -> Self {
        Self::on(config.accent, config.text, config.background)
    }

    /// For text on a picture, which is shaded towards black under light text and towards white under dark text.
    pub fn on_picture(config: &ScreenConfig) -> Self {
        Self::on_shaded(config.accent, config.text)
    }

    pub fn on_shaded(accent: Rgb, text: Rgb) -> Self {
        // The worst that can be behind the text: a white picture under the dark shade, or the reverse.
        let level = (255.0 * if is_dark(text) { 1.0 - SHADE_LEFT } else { SHADE_LEFT }) as u8;
        Self::on(accent, text, Rgb::new(level, level, level))
    }

    pub fn on(accent: Rgb, text: Rgb, back: Rgb) -> Self {
        // Once text has to change anyway, make it properly clear: nobody picks black on black for a dark grey.
        let text = shade::legible(text, back, FOR_TEXT, 12.0);
        let accent = shape(accent, back);
        Self {
            back,
            text,
            muted: shade::legible(shade::mix(text, back, 0.28), back, FOR_TEXT, FOR_TEXT),
            // The same step looks much stronger on a light background than on a dark one.
            track: shade::mix(back, text, if is_light(back) { 0.13 } else { 0.24 }),
            accent,
            second: shape(partner(accent), back),
            warm: shape(Rgb::new(0xFF, 0xB2, 0x2E), back),
            hot: shape(Rgb::new(0xFF, 0x4B, 0x3A), back),
        }
    }

    /// From 0, normal, through a half, warm, to 1, too hot.
    pub fn heated(&self, color: Rgb, heat: f64) -> Rgb {
        if heat <= 0.0 {
            color
        } else if heat < 0.5 {
            shade::turn(color, self.warm, heat * 2.0)
        } else {
            shade::mix(self.warm, self.hot, heat * 2.0 - 1.0)
        }
    }

    /// The same colour for small words, which need more contrast than an arc.
    pub fn for_words(&self, color: Rgb) -> Rgb {
        shade::legible(color, self.back, FOR_TEXT, FOR_TEXT)
    }

    /// The background where a coloured light falls on it. On a light background a little already looks like a stain.
    pub fn lit(&self, light: Rgb) -> Rgb {
        shade::mix(self.back, light, if is_light(self.back) { 0.07 } else { 0.2 })
    }

    /// Behind text on a picture.
    pub fn shadow(&self) -> Rgb {
        if self.is_text_dark() { Rgb::WHITE } else { Rgb::BLACK }
    }

    pub fn is_text_dark(&self) -> bool {
        is_dark(self.text)
    }
}

fn is_light(color: Rgb) -> bool {
    shade::contrast(color, Rgb::WHITE) < 3.0
}

fn is_dark(color: Rgb) -> bool {
    shade::contrast(color, Rgb::WHITE) > shade::contrast(color, Rgb::BLACK)
}

/// Colours stay as close to the original as they can. A grey has nothing to lose.
fn shape(color: Rgb, back: Rgb) -> Rgb {
    let better = if shade::hue(color).is_some() { FOR_SHAPES } else { 8.0 };
    shade::legible(color, back, FOR_SHAPES, better)
}

/// A second colour that is clearly not the first, and does not look hot when nothing is.
fn partner(accent: Rgb) -> Rgb {
    const WARM: f64 = 50.0;
    let Some(hue) = shade::hue(accent) else { return Rgb::new(0x4C, 0xC2, 0xFF) };
    let from_warm = |hue: f64| ((hue - WARM + 540.0) % 360.0 - 180.0).abs();
    let (left, right) = ((hue + 270.0) % 360.0, (hue + 90.0) % 360.0);
    shade::with_hue(accent, if from_warm(left) > from_warm(right) { left } else { right })
}
