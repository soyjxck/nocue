// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use image_webp::{DecodingError, WebPDecoder};

use super::{Film, Problem, exif, profile::Profile};

impl From<DecodingError> for Problem {
    fn from(_: DecodingError) -> Self {
        Problem::Damaged
    }
}

pub fn read(file: &[u8], film: &mut Film<'_>) -> Result<(), Problem> {
    let (width, height, frames) = survey(file).ok_or(Problem::Damaged)?;
    let exif = Chunks(file.get(12..).unwrap_or_default()).find_map(|(name, body)| body.ok().filter(|_| name == *b"EXIF"));
    film.upright = exif.and_then(exif::orientation).unwrap_or(1);
    let part = film.start(width, height, frames.unwrap_or(1))?;
    let mut decoder = WebPDecoder::new(film.reader(file))?;
    decoder.set_memory_limit(super::MAX_FILE);
    film.profile = decoder.icc_profile()?.and_then(|data| Profile::read(&data));

    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let mut pixels = vec![0; width * height * channels];
    let show = |pixels: &[u8], film: &mut Film<'_>, shown: Duration| {
        film.rows(pixels, width, part, channels)?;
        film.frame(shown)
    };
    if frames.is_none() {
        decoder.read_image(&mut pixels)?;
        return show(&pixels, film, Duration::ZERO);
    }
    for _ in 0..decoder.num_frames() {
        film.check()?;
        // A file that was cut short ends in a partial frame. The ones before it are fine.
        let Ok(milliseconds) = decoder.read_frame(&mut pixels) else { break };
        show(&pixels, film, super::shown(milliseconds))?;
    }
    Ok(())
}

/// The size of the picture, and the number of frames if it is animated.
///
/// The decoder unpacks a picture before it compares its size with the one in the file's header, so a tiny file could make it ask for
/// hundreds of megabytes. This compares all sizes first. `None` when they do not match.
fn survey(file: &[u8]) -> Option<(usize, usize, Option<usize>)> {
    let mut chunks = Chunks(file.get(12..)?);
    let (name, body) = chunks.next()?;
    if name != *b"VP8X" {
        let (width, height) = size(name, body.ok()?)?;
        return Some((width, height, None));
    }
    let body = body.ok()?;
    let canvas = (number(body, 4, 3)? + 1, number(body, 7, 3)? + 1);
    let mut frames = None;
    for (name, body) in chunks {
        if name == *b"ANMF" {
            // The last one may be cut short. What is there of it must still be right.
            let body = body.unwrap_or_else(|rest| rest);
            let (Some(width), Some(height)) = (number(body, 6, 3), number(body, 9, 3)) else { continue };
            for (name, body) in Chunks(body.get(16..)?) {
                if size(name, body.unwrap_or_else(|rest| rest)).is_some_and(|size| size != (width + 1, height + 1)) {
                    return None;
                }
            }
            frames = Some(frames.unwrap_or(0) + 1);
        } else if frames.is_none() && matches!(&name, b"VP8 " | b"VP8L") && size(name, body.ok()?)? != canvas {
            return None;
        }
    }
    // The decoder goes by this flag, not by what follows.
    let animated = body.first()? & 0x02 != 0;
    if animated != frames.is_some() { None } else { Some((canvas.0, canvas.1, frames)) }
}

/// The size a compressed picture has by its own header. `None` for any other chunk.
fn size(name: [u8; 4], body: &[u8]) -> Option<(usize, usize)> {
    match &name {
        b"VP8 " if body.get(3..6)? == [0x9D, 0x01, 0x2A] => Some((number(body, 6, 2)? & 0x3FFF, number(body, 8, 2)? & 0x3FFF)),
        b"VP8L" if body.first() == Some(&0x2F) => {
            let bits = number(body, 1, 4)?;
            Some(((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1))
        }
        _ => None,
    }
}

/// Little-endian.
fn number(data: &[u8], at: usize, bytes: usize) -> Option<usize> {
    Some(data.get(at..at + bytes)?.iter().rev().fold(0, |sum, byte| sum << 8 | usize::from(*byte)))
}

/// Name and content of each part of a RIFF file. A part that is cut short comes as `Err` with what there is of it.
struct Chunks<'a>(&'a [u8]);

impl<'a> Iterator for Chunks<'a> {
    type Item = ([u8; 4], Result<&'a [u8], &'a [u8]>);

    fn next(&mut self) -> Option<Self::Item> {
        let (head, rest) = self.0.split_at_checked(8)?;
        let (name, length) = (head[..4].try_into().ok()?, number(head, 4, 4)?);
        self.0 = rest.get(length + length % 2..).unwrap_or_default();
        Some((name, rest.get(..length).ok_or(rest)))
    }
}
