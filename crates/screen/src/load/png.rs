// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use png::{Decoder, Limits, Transformations};

use super::{Film, Problem, exif, profile::Profile};

impl From<png::DecodingError> for Problem {
    fn from(_: png::DecodingError) -> Self {
        Problem::Damaged
    }
}

/// An animated PNG counts as the still that every other program shows.
pub fn read(file: &[u8], film: &mut Film<'_>) -> Result<(), Problem> {
    let mut decoder = Decoder::new_with_limits(film.reader(file), Limits { bytes: 32 << 20 });
    decoder.set_transformations(Transformations::normalize_to_color8());
    decoder.set_ignore_text_chunk(true);
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    let (width, height, interlaced) = (info.width as usize, info.height as usize, info.interlaced);
    film.upright = info.exif_metadata.as_deref().and_then(exif::orientation).unwrap_or(1);
    film.profile = info.icc_profile.as_deref().filter(|_| info.srgb.is_none()).and_then(Profile::read);
    let part = film.start(width, height, 1)?;

    let channels = reader.output_color_type().0.samples();
    if interlaced {
        // Comes in seven passes over the whole picture, so all of it has to be in memory.
        let mut pixels = vec![0; reader.output_buffer_size().ok_or(Problem::Damaged)?];
        reader.next_frame(&mut pixels)?;
        film.rows(&pixels, width, part, channels)?;
    } else {
        let across = part.left * channels..(part.left + part.width) * channels;
        for y in 0..height {
            let row = reader.next_row()?.ok_or(Problem::Damaged)?;
            if (part.top..part.top + part.height).contains(&y) {
                film.row(y - part.top, row.data().get(across.clone()).ok_or(Problem::Damaged)?, channels)?;
            }
        }
    }
    film.frame(Duration::ZERO)
}
