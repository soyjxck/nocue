// SPDX-License-Identifier: GPL-3.0-or-later
use std::{any::Any, sync::Arc, time::Duration};

use nocue_core::{
    color::Rgb,
    screen::{SCREEN_SIZE as SIZE, ScreenMedia},
};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace},
};

use crate::{
    canvas::{Pixel, opaque},
    jpeg,
};

/// The user's picture or animation, as it lies on the screen.
pub struct Media {
    frames: Vec<Frame>,
    /// How much of each pixel the picture covers, for `Frame::Jpeg`, which cannot say it itself. `None` when it is all of it.
    mask: Option<Vec<u8>>,
    /// For an animation: from the start until each frame ends.
    ends: Vec<Duration>,
}

/// A still is kept as pixels, an animation as one small file per frame: 600 frames of pixels would take half a gigabyte.
/// All of these were written by us and never contain bytes from the user's file.
pub enum Frame {
    /// Premultiplied, like everything else here.
    Pixels(Vec<Pixel>),
    /// Black where the picture does not reach.
    Jpeg(Arc<[u8]>),
    /// For a frame one can see through.
    Png(Vec<u8>),
}

impl Frame {
    pub fn jpeg(pixels: &[Pixel], quality: u8) -> Self {
        Frame::Jpeg(jpeg::encode(pixels, quality).into())
    }

    pub fn png(pixels: &[Pixel]) -> Self {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, SIZE as u32, SIZE as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_compression(png::Compression::Fastest);
        // Writing to memory cannot fail. If it did, `read` would find out.
        let _ = encoder.write_header().and_then(|mut writer| writer.write_image_data(pixels.as_flattened()));
        Frame::Png(file)
    }

    pub fn bytes(&self) -> usize {
        match self {
            Frame::Pixels(pixels) => size_of_val(pixels.as_slice()),
            Frame::Jpeg(jpeg) => jpeg.len(),
            Frame::Png(png) => png.len(),
        }
    }
}

impl Media {
    pub fn still(pixels: Vec<Pixel>) -> Self {
        Self { frames: vec![Frame::Pixels(pixels)], mask: None, ends: Vec::new() }
    }

    /// Of at least two frames, each with the time it is shown.
    pub fn animation(frames: Vec<(Frame, Duration)>, mask: Option<Vec<u8>>) -> Self {
        let mut end = Duration::ZERO;
        let ends = frames.iter().map(|(_, time)| {
            end += *time;
            end
        });
        Self { ends: ends.collect(), frames: frames.into_iter().map(|(frame, _)| frame).collect(), mask }
    }

    /// The frame to show, and how much longer. Animations repeat for ever, whatever the file says.
    pub fn at(&self, time: Duration) -> (usize, Duration) {
        let total = self.duration();
        if total.is_zero() {
            return (0, Duration::MAX);
        }
        let at = Duration::from_nanos((time.as_nanos() % total.as_nanos()) as u64);
        let frame = self.ends.partition_point(|end| *end <= at);
        (frame, self.ends[frame.min(self.ends.len() - 1)] - at)
    }

    /// A frame that is ready to be sent as it is, on a background of this colour.
    pub fn jpeg(&self, frame: usize, backdrop: Rgb) -> Option<&Arc<[u8]>> {
        match self.frames.get(frame) {
            Some(Frame::Jpeg(jpeg)) if self.mask.is_none() || backdrop == Rgb::BLACK => Some(jpeg),
            _ => None,
        }
    }

    /// Fills `into` with the pixels of a frame. False when that is not possible, which should never happen.
    pub fn read(&self, frame: usize, into: &mut [Pixel]) -> bool {
        match self.frames.get(frame) {
            Some(Frame::Pixels(pixels)) if pixels.len() == into.len() => into.copy_from_slice(pixels),
            Some(Frame::Jpeg(jpeg)) => {
                let options = jpeg::reading().jpeg_set_out_colorspace(ColorSpace::RGBA);
                if JpegDecoder::new_with_options(ZCursor::new(jpeg), options).decode_into(into.as_flattened_mut()).is_err() {
                    return false;
                }
                // Colour within alpha, or the noise of the JPEG would show beside the picture.
                for (pixel, cover) in into.iter_mut().zip(self.mask.iter().flatten()) {
                    *pixel = pixel.map(|value| value.min(*cover));
                }
            }
            Some(Frame::Png(png)) => {
                let Ok(mut reader) = png::Decoder::new(std::io::Cursor::new(png)).read_info() else { return false };
                return reader.next_frame(into.as_flattened_mut()).is_ok();
            }
            _ => return false,
        }
        true
    }

    #[cfg(test)]
    pub fn stored(&self) -> usize {
        self.frames.iter().map(Frame::bytes).sum()
    }
}

impl ScreenMedia for Media {
    fn frame_count(&self) -> usize {
        self.frames.len()
    }
    fn duration(&self) -> Duration {
        self.ends.last().copied().unwrap_or_default()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Puts a premultiplied pixel over an opaque one.
pub fn over(above: Pixel, below: Pixel) -> Pixel {
    let clear = 255 - u32::from(above[3]);
    if clear == 0 {
        return above;
    }
    let part = |i: usize| (u32::from(above[i]) + (u32::from(below[i]) * clear + 127) / 255).min(255) as u8;
    opaque(Rgb::new(part(0), part(1), part(2)))
}
