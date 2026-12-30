// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads the user's pictures.
//!
//! Files come from users and are decoded in a service that runs as SYSTEM. So only four formats get as far as a decoder, all decoders
//! are free of unsafe code, sizes are checked before memory for pixels is set aside, and everything can be stopped.
pub mod exif;
mod gif;
mod jpeg;
mod placing;
mod png;
mod profile;
mod scaler;
mod slanted;
mod webp;

use std::{
    io::{BufReader, Cursor, Read, Seek, SeekFrom},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::Duration,
};

use nocue_core::{
    limit::Stop,
    screen::{Framing, MediaInfo, MediaLoader, ScreenMedia},
};

use self::{
    placing::{Part, Placer},
    profile::Profile,
};
use crate::{
    canvas::Pixel,
    media::{Frame, Media},
};

pub const MAX_FILE: usize = 32 << 20;
/// Of an animation.
pub const MAX_SIDE: usize = 4096;
/// Pixels in a still picture. Enough for the 24 megapixels of a phone or a camera.
pub const MAX_STILL: usize = 26_000_000;
pub const MAX_FRAMES: usize = 600;
/// All frames together. A small file can unpack to billions of pixels; this keeps the longest load to seconds.
const MAX_PIXELS: u64 = 500_000_000;
/// What an animation may take once it is loaded. 600 frames of a film take about 40 MB.
const MAX_STORED: usize = 96 << 20;

/// Good enough to be sent to the screen as it is.
const STORED_QUALITY: u8 = 90;

const DAMAGED: &str = "This picture is damaged or incomplete. Save it again or choose another one.";

/// PNG, JPEG, WebP and GIF.
#[derive(Clone, Copy, Debug, Default)]
pub struct Loader;

impl MediaLoader for Loader {
    fn load(&self, file: &[u8], stop: &Stop) -> Result<Arc<dyn ScreenMedia>, String> {
        self.load_framed(file, Framing::default(), stop)
    }

    fn load_framed(&self, file: &[u8], framing: Framing, stop: &Stop) -> Result<Arc<dyn ScreenMedia>, String> {
        read(file, framing, stop, MAX_STORED).map(|(_, media)| Arc::new(media) as Arc<dyn ScreenMedia>)
    }

    /// Does exactly what `load` does, so that nothing gets into the library that cannot be shown.
    fn inspect(&self, file: &[u8], stop: &Stop) -> Result<MediaInfo, String> {
        read(file, Framing::default(), stop, MAX_STORED).map(|(info, _)| info)
    }
}

pub fn read(file: &[u8], framing: Framing, stop: &Stop, max_stored: usize) -> Result<(MediaInfo, Media), String> {
    if file.is_empty() {
        return Err("This file is empty. Choose another one.".into());
    }
    if file.len() > MAX_FILE {
        return Err(format!("This file is {} MB. Choose one of at most {} MB.", file.len().div_ceil(1 << 20), MAX_FILE >> 20));
    }
    let decode: fn(&[u8], &mut Film<'_>) -> Result<(), Problem> = match file {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n', ..] => png::read,
        [0xFF, 0xD8, 0xFF, ..] => jpeg::read,
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => gif::read,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => webp::read,
        _ => return Err("noCUE cannot read this file. Choose a PNG, JPEG, WebP or GIF picture.".into()),
    };
    let mut film =
        Film { stop, max_stored, framing, info: None, placer: None, upright: 1, profile: None, first: None, frames: vec![], stored: 0 };
    // None of the decoders is known to panic. If one ever does, the file is to blame and the service must not suffer.
    let result = catch_unwind(AssertUnwindSafe(|| decode(file, &mut film).and_then(|()| film.finish())));
    match result {
        _ if stop.is_requested() => Err("Stopped.".into()),
        Ok(Ok(done)) => Ok(done),
        Ok(Err(Problem::Refused(message))) => Err(message),
        Ok(Err(Problem::TooLarge)) => Err("This animation is too large for the pump screen. Choose a smaller or shorter one.".into()),
        Ok(Err(Problem::Damaged)) | Err(_) => Err(DAMAGED.into()),
    }
}

enum Problem {
    /// Also when a stop was requested, because the decoders then find the file cut short.
    Damaged,
    TooLarge,
    Refused(String),
}

/// What a decoder hands its pictures to. It keeps the limits, and turns every frame into what the screen needs.
struct Film<'a> {
    stop: &'a Stop,
    max_stored: usize,
    framing: Framing,
    info: Option<MediaInfo>,
    placer: Option<Placer>,
    /// How the picture has to be turned, as in Exif. Has to be known before `start`.
    upright: u8,
    profile: Option<Profile>,
    /// Kept as it is until there is a second one.
    first: Option<Finished>,
    frames: Vec<(Frame, Duration)>,
    stored: usize,
}

struct Finished {
    pixels: Vec<Pixel>,
    /// The picture itself is. One can only see through where it does not reach.
    is_opaque: bool,
    shown: Duration,
}

impl Film<'_> {
    /// Before anything is decoded. What it returns is the part of the picture that is needed.
    fn start(&mut self, width: usize, height: usize, frames: usize) -> Result<Part, Problem> {
        if width == 0 || height == 0 || frames == 0 {
            return Err(Problem::Damaged);
        }
        if frames == 1 && width * height > MAX_STILL {
            let message = format!("This picture is {width} x {height} pixels. Choose one of at most {} megapixels.", MAX_STILL / 1_000_000);
            return Err(Problem::Refused(message));
        }
        if frames > 1 && width.max(height) > MAX_SIDE {
            let message = format!("This animation is {width} x {height} pixels. Choose one of at most {MAX_SIDE} x {MAX_SIDE}.");
            return Err(Problem::Refused(message));
        }
        if frames > MAX_FRAMES {
            return Err(Problem::Refused(format!("This animation has {frames} frames. Choose one with at most {MAX_FRAMES}.")));
        }
        if frames > 1 && (width * height * frames) as u64 > MAX_PIXELS {
            return Err(Problem::TooLarge);
        }
        self.info = Some(MediaInfo { width: width as u32, height: height as u32, frame_count: 0 });
        let (placer, part) = Placer::new(width, height, self.upright, self.framing);
        self.placer = Some(placer);
        Ok(part)
    }

    fn check(&self) -> Result<(), Problem> {
        if self.stop.is_requested() { Err(Problem::Damaged) } else { Ok(()) }
    }

    /// All rows of the part out of a whole picture.
    fn rows(&mut self, picture: &[u8], width: usize, part: Part, channels: usize) -> Result<(), Problem> {
        for (y, row) in picture.chunks_exact(width * channels).skip(part.top).take(part.height).enumerate() {
            self.row(y, &row[part.left * channels..(part.left + part.width) * channels], channels)?;
        }
        Ok(())
    }

    /// One row of the part: 1 grey, 2 grey and alpha, 3 red, green and blue, or 4 with alpha. Not premultiplied.
    fn row(&mut self, y: usize, row: &[u8], channels: usize) -> Result<(), Problem> {
        self.check()?;
        let placer = self.placer.as_mut().ok_or(Problem::Damaged)?;
        let faded = |color: [u8; 3], alpha: u8| {
            let part = f32::from(alpha) / 255.0;
            [f32::from(color[0]) * part, f32::from(color[1]) * part, f32::from(color[2]) * part, f32::from(alpha)]
        };
        match channels {
            1 => placer.row(y, row.iter().map(|v| faded([*v; 3], 255))),
            2 => placer.row(y, row.as_chunks().0.iter().map(|[v, a]| faded([*v; 3], *a))),
            3 => placer.row(y, row.as_chunks().0.iter().map(|[r, g, b]| faded([*r, *g, *b], 255))),
            _ => placer.row(y, row.as_chunks().0.iter().map(|[r, g, b, a]| faded([*r, *g, *b], *a))),
        }
        Ok(())
    }

    /// After all rows of a picture.
    fn frame(&mut self, shown: Duration) -> Result<(), Problem> {
        self.check()?;
        let placer = self.placer.as_mut().ok_or(Problem::Damaged)?;
        let mut pixels = placer.take();
        if let Some(profile) = &self.profile {
            profile.apply(&mut pixels);
        }
        let is_opaque = pixels.iter().all(|pixel| pixel[3] == 255);
        placer.cut(&mut pixels);
        let finished = Finished { pixels, is_opaque, shown };
        if self.first.is_none() && self.frames.is_empty() {
            self.first = Some(finished);
            return Ok(());
        }
        for Finished { pixels, is_opaque, shown } in self.first.take().into_iter().chain([finished]) {
            let frame = if is_opaque { Frame::jpeg(&pixels, STORED_QUALITY) } else { Frame::png(&pixels) };
            self.stored += frame.bytes();
            self.frames.push((frame, shown));
        }
        if self.stored > self.max_stored { Err(Problem::TooLarge) } else { Ok(()) }
    }

    fn finish(&mut self) -> Result<(MediaInfo, Media), Problem> {
        self.check()?;
        let mut info = self.info.ok_or(Problem::Damaged)?;
        if self.upright >= 5 {
            (info.width, info.height) = (info.height, info.width);
        }
        let media = match self.first.take() {
            Some(only) => Media::still(only.pixels),
            None if self.frames.is_empty() => return Err(Problem::Damaged),
            None => Media::animation(std::mem::take(&mut self.frames), self.placer.as_ref().and_then(Placer::mask)),
        };
        info.frame_count = media.frame_count();
        Ok((info, media))
    }

    fn reader<'f>(&self, file: &'f [u8]) -> BufReader<Watched<'f>> {
        BufReader::with_capacity(32 << 10, Watched { file: Cursor::new(file), stop: self.stop.clone() })
    }
}

/// A file that cannot be read any further once a stop is requested, which ends a decoder that is busy with it.
struct Watched<'a> {
    file: Cursor<&'a [u8]>,
    stop: Stop,
}

impl Read for Watched<'_> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.is_requested() { Err(std::io::Error::other("stopped")) } else { self.file.read(into) }
    }
}

impl Seek for Watched<'_> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

/// Browsers show frames that ask for 10 ms or less for 100 ms, and animations are made with that in mind.
fn shown(milliseconds: u32) -> Duration {
    Duration::from_millis(if milliseconds <= 10 { 100 } else { milliseconds.into() })
}
