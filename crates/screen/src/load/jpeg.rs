// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use zune_jpeg::{JpegDecoder, errors::DecodeErrors, zune_core::colorspace::ColorSpace};

use super::{Film, Problem, exif, profile::Profile};
use crate::jpeg::reading;

impl From<DecodeErrors> for Problem {
    fn from(_: DecodeErrors) -> Self {
        Problem::Damaged
    }
}

pub fn read(file: &[u8], film: &mut Film<'_>) -> Result<(), Problem> {
    // The decoder forgives the small mistakes that cameras make. But it also fills what is missing with grey, without a word.
    if !is_whole(file) {
        return Err(Problem::Damaged);
    }
    let any = usize::from(u16::MAX);
    let options = reading().set_strict_mode(false).set_max_width(any).set_max_height(any);
    let mut decoder = JpegDecoder::new_with_options(film.reader(file), options.jpeg_set_out_colorspace(ColorSpace::RGB));
    decoder.decode_headers()?;
    let (width, height) = decoder.dimensions().ok_or(Problem::Damaged)?;
    film.upright = decoder.exif().and_then(|data| exif::orientation(data)).unwrap_or(1);
    film.profile = decoder.icc_profile().and_then(|data| Profile::read(&data));
    let part = film.start(width, height, 1)?;

    let pixels = decoder.decode()?;
    if pixels.len() < width * height * 3 {
        return Err(Problem::Damaged);
    }
    film.rows(&pixels, width, part, 3)?;
    film.frame(Duration::ZERO)
}

/// Whether the file has an end mark. Those of small pictures inside its headers do not count.
fn is_whole(file: &[u8]) -> bool {
    // A mark is FF and a byte that is not 0, which stands for a real FF, nor FF, which is only filling.
    let mark = |from: usize| Some(from + file.get(from..)?.windows(2).position(|w| w[0] == 0xFF && !matches!(w[1], 0 | 0xFF))?);
    let mut at = 2;
    while let Some(found) = mark(at) {
        at = match (file[found + 1], file.get(found + 2..found + 4)) {
            (0xD9, _) => return true,
            (0x01 | 0xD0..=0xD8, _) => found + 2,
            (_, Some(length)) => found + 2 + usize::from(u16::from_be_bytes([length[0], length[1]])),
            _ => return false,
        };
    }
    false
}
