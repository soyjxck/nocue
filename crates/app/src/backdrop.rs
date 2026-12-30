// SPDX-License-Identifier: GPL-3.0-or-later
//! The light that falls on the hardware from above. So soft a light has too few shades on a screen and would show rings, so every pixel is
//! rounded up or down by chance. Slint's own gradients can't do that.

use slint::{Color, Image, Rgb8Pixel, SharedPixelBuffer};

/// How far the light reaches from its middle, by the size of the window, and at least how far down.
const REACH: f32 = 0.8;
const LEAST_DOWN: f32 = 500.0;
/// It begins this far down, so that the top of the window is of one piece with its title bar.
const BEGINS: f32 = 110.0;
/// One pixel stands for this many of the screen in each direction. Nobody can see the difference, and it takes a quarter of the memory.
const COARSE: f32 = 2.0;
const SHADES: usize = 1024;

/// All sizes are logical pixels of the window.
#[derive(Clone, Copy)]
pub struct Light {
    pub size: (f32, f32),
    pub middle: (f32, f32),
    pub scale: f32,
    pub back: Color,
    /// What the back looks like in the middle of the light.
    pub lit: Color,
}

/// From 0 to 1 without a corner at either end.
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

pub fn draw(light: &Light) -> Image {
    let one = COARSE / light.scale.max(0.1);
    let count = |length: f32| (length / one).ceil().clamp(1.0, 8192.0) as u32;
    let (width, height) = (count(light.size.0), count(light.size.1));
    // How bright it is, by the square of the distance from the middle.
    let shades: Vec<u32> = (0..SHADES)
        .map(|i| {
            let far = (i as f32 / SHADES as f32).sqrt();
            ((1.0 - smooth(far)).powf(1.2) * 256.0) as u32
        })
        .collect();
    let distance = |i: u32, middle: f32, reach: f32| ((i as f32 + 0.5) * one - middle).powi(2) / (reach * reach) * SHADES as f32;
    let across: Vec<f32> = (0..width).map(|x| distance(x, light.middle.0, light.size.0 * REACH)).collect();
    let (back, lit) = (light.back, light.lit);
    let parts =
        [(back.red(), lit.red()), (back.green(), lit.green()), (back.blue(), lit.blue())].map(|(a, b)| (u32::from(a), u32::from(b)));

    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
    // The same grain every time: xorshift with a fixed seed.
    let mut chance = 0x9E37_79B9_u32;
    for (y, line) in buffer.make_mut_slice().chunks_exact_mut(width as usize).enumerate() {
        let down = distance(y as u32, light.middle.1, (light.size.1 * REACH).max(LEAST_DOWN));
        let begun = (smooth(y as f32 * one / BEGINS) * 256.0) as u32;
        for (pixel, across) in line.iter_mut().zip(&across) {
            chance ^= chance << 13;
            chance ^= chance >> 17;
            chance ^= chance << 5;
            let shade = shades.get((across + down) as usize).map_or(0, |shade| (shade * begun) >> 8);
            // The same chance for all three, so that no pixel gets a colour.
            let [r, g, b] = parts.map(|(back, lit)| ((back * (256 - shade) + lit * shade + (chance >> 24)) >> 8) as u8);
            *pixel = Rgb8Pixel::new(r, g, b);
        }
    }
    Image::from_rgb8(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_falls_on_its_middle_and_fades_without_steps() {
        let (back, lit) = (Color::from_rgb_u8(11, 12, 14), Color::from_rgb_u8(44, 45, 47));
        let light = Light { size: (900.0, 600.0), middle: (450.0, 160.0), scale: 1.0, back, lit };
        let image = draw(&light);
        let pixels = image.to_rgb8().expect("made from pixels");
        assert_eq!((pixels.width(), pixels.height()), (450, 300));
        // The mean of a small field, because single pixels are left to chance.
        let mean = |x: usize, y: usize| {
            let field = (0..12).flat_map(|dy| (0..12).map(move |dx| (y + dy) * 450 + x + dx));
            field.map(|i| f32::from(pixels.as_slice()[i].r)).sum::<f32>() / 144.0
        };
        assert!((mean(219, 74) - 44.0).abs() < 0.6 && mean(0, 280) < 14.0);
        assert!(pixels.as_slice()[..450].iter().all(|p| p.r == 11), "one piece with the title bar");
        let way: Vec<f32> = (0..20).map(|i| mean(225 + i * 8, 74)).collect();
        assert!(way.windows(2).all(|two| two[1] < two[0] + 0.2 && two[0] - two[1] < 2.6), "{way:?}");
        // Whatever the size is for a moment.
        draw(&Light { size: (0.0, 0.0), ..light });
        draw(&Light { size: (700.0, 0.5), scale: 0.0, ..light });
    }
}
