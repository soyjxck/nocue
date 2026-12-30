// SPDX-License-Identifier: GPL-3.0-or-later
//! Writes the pictures for the pump screen: baseline JPEG with the colours at half size, in a single scan with the standard tables.
//! That is what the reference is known to send.
use jpeg_encoder::{ChromaSubsamplingMethod, Encoder, ImageBuffer, JpegColorType, SamplingFactor};
use nocue_core::screen::{MAX_SCREEN_JPEG, SCREEN_SIZE as SIZE};
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::canvas::{Pixel, rows};

pub fn encode(pixels: &[Pixel], quality: u8) -> Vec<u8> {
    let mut quality = quality.clamp(1, 100);
    loop {
        let mut jpeg = Vec::with_capacity(48 * 1024);
        let mut encoder = Encoder::new(&mut jpeg, quality);
        encoder.set_sampling_factor(SamplingFactor::F_2_2);
        encoder.set_chroma_subsampling_method(ChromaSubsamplingMethod::Nearest);
        // The size is fixed and the target is memory, so there is nothing that can fail.
        let done = encoder.encode_image(Rows(pixels)).is_ok();
        if !done || jpeg.len() <= MAX_SCREEN_JPEG || quality <= 10 {
            count_from_one(&mut jpeg);
            return jpeg;
        }
        quality -= 10;
    }
}

/// The encoder calls the components 0, 1 and 2. In JFIF, and from the reference, they are 1, 2 and 3. Most decoders do not care, but
/// nobody knows about the one in the screen.
fn count_from_one(jpeg: &mut [u8]) {
    let mut rest = jpeg.get_mut(2..).unwrap_or_default();
    while let [0xFF, kind, high, low, body @ ..] = rest {
        let names = match kind {
            0xC0 => [6, 9, 12],
            0xDA => [1, 3, 5],
            _ => [usize::MAX; 3],
        };
        for name in names {
            if let Some(name) = body.get_mut(name) {
                *name += 1;
            }
        }
        // The rest is the picture itself.
        if *kind == 0xDA {
            return;
        }
        let length = usize::from(u16::from_be_bytes([*high, *low]));
        rest = body.get_mut(length.saturating_sub(2)..).unwrap_or_default();
    }
}

/// Every JPEG has to be read with these. The decoder has faster parts with unsafe code. We build it without them, but Cargo builds it
/// only once for the service and the app together, and there Slint asks for them. So they are turned off here as well.
pub fn reading() -> DecoderOptions {
    DecoderOptions::default().set_use_unsafe(false)
}

/// Hands the encoder finished brightness and colour values, which is a third faster than letting it work them out.
struct Rows<'a>(&'a [Pixel]);

impl ImageBuffer for Rows<'_> {
    fn get_jpeg_color_type(&self) -> JpegColorType {
        JpegColorType::Ycbcr
    }
    fn width(&self) -> u16 {
        SIZE as u16
    }
    fn height(&self) -> u16 {
        SIZE as u16
    }
    fn fill_buffers(&self, y: u16, [luma, blue, red, _]: &mut [Vec<u8>; 4]) {
        let mut rows = rows(self.0).skip(usize::from(y));
        let Some(row) = rows.next() else { return };
        luma.extend(
            row.iter().map(|&[r, g, b, _]| ((19_595 * i32::from(r) + 38_470 * i32::from(g) + 7_471 * i32::from(b) + 0x7FFF) >> 16) as u8),
        );
        // The encoder only takes every second value of every second row. Those get the average of four pixels.
        let below = rows.next().filter(|_| y.is_multiple_of(2));
        let Some(below) = below else {
            blue.resize(blue.len() + SIZE, 0);
            red.resize(red.len() + SIZE, 0);
            return;
        };
        let sums = row.as_chunks::<2>().0.iter().zip(below.as_chunks::<2>().0).map(|(upper, lower)| {
            let sum = |i: usize| i32::from(upper[0][i]) + i32::from(upper[1][i]) + i32::from(lower[0][i]) + i32::from(lower[1][i]);
            [sum(0), sum(1), sum(2)]
        });
        const HALF: i32 = (128 << 18) + 0x1FFFF;
        for [r, g, b] in sums {
            let (cb, cr) = (-11_059 * r - 21_709 * g + 32_768 * b, 32_768 * r - 27_439 * g - 5_329 * b);
            blue.extend([((cb + HALF) >> 18) as u8; 2]);
            red.extend([((cr + HALF) >> 18) as u8; 2]);
        }
    }
}
