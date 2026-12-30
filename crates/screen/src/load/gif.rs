// SPDX-License-Identifier: GPL-3.0-or-later
use gif::{DecodeOptions, DecodingError, DisposalMethod, MemoryLimit};

use super::{Film, MAX_PIXELS, MAX_STILL, Part, Problem};
use crate::canvas::Pixel;

impl From<DecodingError> for Problem {
    fn from(_: DecodingError) -> Self {
        Problem::Damaged
    }
}

pub fn read(file: &[u8], film: &mut Film<'_>) -> Result<(), Problem> {
    let (count, area) = survey(file, film)?;
    let mut options = DecodeOptions::new();
    options.set_memory_limit(MemoryLimit::Bytes((MAX_STILL as u64).try_into().map_err(|_| Problem::Damaged)?));
    let mut decoder = options.read_info(film.reader(file))?;
    let part = film.start(decoder.width().into(), decoder.height().into(), count)?;
    // Frames may be larger than the picture.
    if area > MAX_PIXELS {
        return Err(Problem::TooLarge);
    }
    let mut stage = Stage { part, pixels: vec![[0; 4]; part.width * part.height], before: None };
    let mut undo = None;
    let mut places = Vec::new();
    while let Ok(Some(frame)) = decoder.next_frame_info() {
        let area = Part { left: frame.left.into(), top: frame.top.into(), width: frame.width.into(), height: frame.height.into() };
        let (transparent, dispose, delay) = (frame.transparent, frame.dispose, frame.delay);
        if area.width * area.height > MAX_STILL {
            break;
        }
        let mut colors: [Pixel; 256] = [[0, 0, 0, 255]; 256];
        for (color, value) in colors.iter_mut().zip(decoder.palette()?.as_chunks::<3>().0) {
            color[..3].copy_from_slice(value);
        }
        places.resize(area.width * area.height, 0);
        // A file that was cut short ends in a partial frame. The ones before it are fine.
        if !places.is_empty() && decoder.read_into_buffer(&mut places).is_err() {
            break;
        }
        stage.undo(undo.take());
        if dispose == DisposalMethod::Previous {
            stage.before = Some(stage.pixels.clone());
        }
        undo = Some((dispose, area));
        stage.draw(area, &places, &colors, transparent);
        for (y, row) in stage.pixels.chunks_exact(part.width).enumerate() {
            film.row(y, row.as_flattened(), 4)?;
        }
        film.frame(super::shown(u32::from(delay) * 10))?;
    }
    Ok(())
}

/// The number of frames and all their pixels, without unpacking them.
fn survey(file: &[u8], film: &Film<'_>) -> Result<(usize, u64), Problem> {
    let mut options = DecodeOptions::new();
    options.skip_frame_decoding(true);
    let mut decoder = options.read_info(film.reader(file))?;
    let (mut count, mut area) = (0, 0u64);
    while let Ok(Some(frame)) = decoder.next_frame_info() {
        count += 1;
        area += u64::from(frame.width) * u64::from(frame.height);
    }
    Ok((count, area))
}

/// What can be seen of the animation at one moment: only the part that ends up on the screen.
struct Stage {
    part: Part,
    pixels: Vec<Pixel>,
    /// How it looked before a frame that is to be undone.
    before: Option<Vec<Pixel>>,
}

impl Stage {
    fn undo(&mut self, last: Option<(DisposalMethod, Part)>) {
        match last {
            Some((DisposalMethod::Background, area)) => self.each_row(area, |_, row| row.fill([0; 4])),
            Some((DisposalMethod::Previous, _)) => {
                if let Some(before) = self.before.take() {
                    self.pixels = before;
                }
            }
            _ => {}
        }
    }

    fn draw(&mut self, area: Part, places: &[u8], colors: &[Pixel; 256], transparent: Option<u8>) {
        self.each_row(area, |start, row| {
            for (pixel, place) in row.iter_mut().zip(&places[start..]) {
                if Some(*place) != transparent {
                    *pixel = colors[usize::from(*place)];
                }
            }
        });
    }

    /// The piece of each row of an area that is needed, with the index of its first pixel in the area.
    fn each_row(&mut self, area: Part, mut action: impl FnMut(usize, &mut [Pixel])) {
        let Part { left, top, width, height } = self.part;
        let (from, to) = (area.left.max(left), (area.left + area.width).min(left + width));
        for y in area.top.max(top)..(area.top + area.height).min(top + height) {
            if from < to {
                let row = (y - top) * width;
                action((y - area.top) * area.width + from - area.left, &mut self.pixels[row + from - left..row + to - left]);
            }
        }
    }
}
