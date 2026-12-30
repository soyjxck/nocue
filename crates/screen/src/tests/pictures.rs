// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures and files for the tests, drawn here so that almost none need to be stored in the repository.
use nocue_core::color::Rgb;

use super::files::{Random, hsv};
use crate::canvas::{Pixel, blend, opaque};

const SIZE: usize = 480;

fn drawn(pixel: impl Fn(f32, f32) -> Pixel) -> Vec<Pixel> {
    (0..SIZE * SIZE).map(|i| pixel((i % SIZE) as f32 + 0.5, (i / SIZE) as f32 + 0.5)).collect()
}

fn disc(pixel: &mut Pixel, x: f32, y: f32, radius: f32, color: Rgb) {
    blend(pixel, color, (radius + 0.5 - x.hypot(y)).max(0.0));
}

pub fn solid(color: Rgb) -> Vec<Pixel> {
    vec![opaque(color); SIZE * SIZE]
}

pub fn landscape() -> Vec<Pixel> {
    let sky = [[27.0, 42.0, 92.0], [217.0, 106.0, 123.0], [255.0, 207.0, 138.0]];
    let ridges =
        [(270.0, 60.0, Rgb::new(0x8C, 0x4A, 0x6E)), (330.0, 45.0, Rgb::new(0x4E, 0x2F, 0x5C)), (400.0, 30.0, Rgb::new(0x24, 0x1B, 0x3A))];
    drawn(|x, y| {
        let at = (y / 165.0).min(2.0);
        let (from, to) = if at < 1.0 { (sky[0], sky[1]) } else { (sky[1], sky[2]) };
        let part = |i: usize| (from[i] + (to[i] - from[i]) * (at - (at - 0.0001).max(0.0).floor())) as u8;
        let mut pixel = [part(0), part(1), part(2), 255];
        disc(&mut pixel, x - 300.0, y - 235.0, 46.0, Rgb::new(0xFF, 0xF1, 0xC9));
        for (base, rough, color) in ridges {
            let edge = base + rough * ((x / 61.0 + base).sin() * 0.6 + (x / 23.0 + base * 2.0).sin() * 0.25);
            blend(&mut pixel, color, (y + 0.5 - edge).max(0.0));
        }
        pixel
    })
}

pub fn white() -> Vec<Pixel> {
    drawn(|x, y| {
        let mut pixel = [255; 4];
        for i in 0..40 {
            let (cx, cy, radius) = (i * 97 % 480, i * 53 % 480, 12 + i % 5 * 9);
            disc(&mut pixel, x - cx as f32, y - cy as f32, radius as f32, Rgb::new(0xE4, 0xEC, 0xF2));
        }
        pixel
    })
}

/// Squares in all colours.
pub fn busy() -> Vec<Pixel> {
    let mut random = Random(7);
    let squares: Vec<Pixel> = (0..24 * 24)
        .map(|_| opaque(hsv(random.below(360) as f32, 0.3 + random.below(70) as f32 / 100.0, 0.4 + random.below(60) as f32 / 100.0)))
        .collect();
    drawn(|x, y| squares[(y / 20.0) as usize * 24 + (x / 20.0) as usize])
}

/// A yellow face on a clear background.
pub fn sticker() -> Vec<Pixel> {
    drawn(|x, y| {
        let mut pixel = [0; 4];
        let cover = (150.5 - (x - 240.0).hypot(y - 240.0)).clamp(0.0, 1.0);
        for (value, color) in pixel.iter_mut().zip([255.0, 216.0, 61.0, 255.0]) {
            *value = (color * cover + 0.5) as u8;
        }
        let dark = Rgb::new(0x2A, 0x22, 0x10);
        for eye in [190.0, 290.0] {
            disc(&mut pixel, x - eye, y - 205.0, 18.0, dark);
        }
        let angle = (y - 240.0).atan2(x - 240.0).to_degrees().clamp(25.0, 155.0).to_radians();
        disc(&mut pixel, x - 240.0 - 75.0 * angle.cos(), y - 240.0 - 75.0 * angle.sin(), 7.0, dark);
        pixel
    })
}

/// From premultiplied pixels to an ordinary file, which has straight ones.
pub fn png(pixels: &[Pixel], width: usize) -> Vec<u8> {
    let straight: Vec<u8> = pixels
        .iter()
        .flat_map(|&[r, g, b, a]| {
            let part = |v: u8| if a == 0 { 0 } else { (u32::from(v) * 255 / u32::from(a)).min(255) as u8 };
            [part(r), part(g), part(b), a]
        })
        .collect();
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width as u32, (pixels.len() / width) as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.write_header().unwrap().write_image_data(&straight).unwrap();
    file
}
