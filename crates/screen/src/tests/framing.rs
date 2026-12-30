// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures that the user has moved, zoomed and turned.
use std::{sync::Arc, time::Duration};

use nocue_core::{
    color::Rgb,
    config::{ScreenConfig, ScreenFace},
    limit::Stop,
    screen::{Framing, MediaLoader, ScreenRenderer},
};

use super::{
    files::{self, Frame, Gif, Random},
    gallery::{Shot, face, preview},
};
use crate::{Loader, Renderer, canvas::Pixel, load, media::Media};

fn framing(zoom: u16, x: i32, y: i32, turn: u16) -> Framing {
    Framing { zoom, x, y, turn }
}

fn framed(file: &[u8], framing: Framing) -> Media {
    load::read(file, framing, &Stop::new(), 96 << 20).unwrap().1
}

fn pixels(file: &[u8], framing: Framing) -> Vec<Pixel> {
    let mut pixels = vec![[9; 4]; 480 * 480];
    assert!(framed(file, framing).read(0, &mut pixels));
    pixels
}

/// A board of fields in colours that are far apart.
struct Board {
    size: [usize; 2],
    field: usize,
}

impl Board {
    fn color(&self, x: usize, y: usize) -> [u8; 4] {
        let number = x / self.field * 5 + y / self.field * 11;
        [(number % 4 * 85) as u8, (number / 4 % 4 * 85) as u8, (number * 7 % 4 * 85) as u8, 255]
    }

    /// Stored as a camera with this orientation would do it.
    fn stored(&self, orientation: u8) -> Vec<u8> {
        let [width, height] = self.size;
        let (w, h) = if orientation < 5 { (width, height) } else { (height, width) };
        // Where the pixel at x, y of the stored picture is in the upright one, by the definition in the Exif standard.
        let upright = |x: usize, y: usize| match orientation {
            1 => (x, y),
            2 => (width - 1 - x, y),
            3 => (width - 1 - x, height - 1 - y),
            4 => (x, height - 1 - y),
            5 => (y, x),
            6 => (width - 1 - y, x),
            7 => (width - 1 - y, height - 1 - x),
            _ => (y, height - 1 - x),
        };
        let pixels = files::painted(w, h, |x, y| {
            let (x, y) = upright(x, y);
            self.color(x, y)
        });
        files::png_with(&pixels, w, png::ColorType::Rgba, |info| {
            info.exif_metadata = Some(files::exif(orientation)[6..].to_vec().into());
        })
    }
}

/// For places on the screen, works out by the definition of `Framing` what has to be there.
#[test]
fn every_point_is_where_it_should_be() {
    let mut random = Random(11);
    let mut seen = [0; 3];
    for round in 0..if cfg!(debug_assertions) { 60 } else { 400 } {
        let size = [[600, 400], [400, 600], [1501, 703], [120, 91], [480, 480], [64, 640]][round % 6];
        let board = Board { size, field: size[0].min(size[1]) / 8 };
        let turn = if round % 3 == 0 { 90 * random.below(4) } else { random.below(360) } as u16;
        let place = |random: &mut Random| random.below(400) as i32 - 200;
        let framing = framing(40 + random.below(261) as u16, place(&mut random), place(&mut random), turn);
        let orientation = 1 + random.below(8) as u8;
        let result = pixels(&board.stored(orientation), framing);

        let [width, height] = size.map(|long| long as f64);
        let step = width.min(height) / 480.0 * 100.0 / f64::from(framing.zoom);
        let (sin, cos) = f64::from(turn).to_radians().sin_cos();
        for _ in 0..400 {
            let (sx, sy) = (random.below(480), random.below(480));
            let (dx, dy) = (sx as f64 + 0.5 - 240.0, sy as f64 + 0.5 - 240.0);
            if dx.hypot(dy) > 238.0 {
                continue;
            }
            let (dx, dy) = (dx - f64::from(framing.x), dy - f64::from(framing.y));
            // Turned back and scaled back, from the middle of the picture.
            let (x, y) = ((dx * cos + dy * sin) * step + width / 2.0, (dy * cos - dx * sin) * step + height / 2.0);
            let place = format!("{size:?} {framing:?} orientation {orientation}: {sx},{sy} is {x:.1},{y:.1}");
            let pixel = result[sy * 480 + sx];
            // As far as the filter reaches from the edge of a field, or of the picture, there is something in between.
            let near = 2.6 * step.max(1.0);
            let outside = (-x).max(x - width).max(-y).max(y - height);
            let field = board.field as f64;
            let edge = [x, y].map(|at| (at / field - (at / field).round()).abs() * field);
            if outside > 1.5 * step {
                assert_eq!(pixel, [0; 4], "{place}");
                seen[0] += 1;
            } else if outside < -near && edge[0] > near && edge[1] > near {
                let expected = board.color(x as usize, y as usize);
                assert!(pixel.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 3), "{place}: {pixel:?} instead of {expected:?}");
                seen[1] += 1;
            } else {
                seen[2] += 1;
            }
        }
    }
    assert!(seen[0] * 20 > seen[1] && seen[1] > seen[2], "{seen:?}");
}

/// Three times as close as usual, a picture three times as large as the screen shows its own pixels, not one of them blurred.
#[test]
fn zooming_in_brings_out_the_original() {
    let _alone = super::alone();
    let side = 1440;
    let mut random = Random(5);
    let noise: Vec<u8> = (0..side * side * 4).map(|i| if i % 4 == 3 { 255 } else { random.next() as u8 }).collect();
    let file = files::png(&noise, side);
    for (x, y) in [(0, 0), (480, -480), (-17, 100)] {
        let result = pixels(&file, framing(300, x, y, 0));
        for i in (0..480 * 480).step_by(11) {
            let (sx, sy) = ((i % 480) as i32, (i / 480) as i32);
            let at = ((sy + 480 - y) * side as i32 + sx + 480 - x) as usize * 4;
            assert_eq!(result[i], noise[at..at + 4], "{x},{y}: {sx},{sy}");
        }
    }
    // Turned upside down as well.
    let result = pixels(&file, framing(300, 0, 0, 180));
    assert!((0..480 * 480).step_by(7).all(|i| {
        let at = ((959 - i / 480) * side + 959 - i % 480) * 4;
        result[i] == noise[at..at + 4]
    }));
}

#[test]
fn whatever_the_picture_does_not_cover_is_clear() {
    let file = files::png(&files::painted(300, 300, |_, _| [200, 100, 50, 255]), 300);
    for (zoom, x, y, turn) in [(50, 0, 0, 0), (50, 0, 0, 45), (50, 40, -30, 17), (33, -100, 90, 270), (10, 0, 0, 5)] {
        let result = pixels(&file, framing(zoom, x, y, turn));
        // As much of it as the picture has. Its edges are neither jagged nor grey.
        let area = result.iter().map(|p| f64::from(p[3]) / 255.0).sum::<f64>();
        let side = 480.0 * f64::from(zoom) / 100.0;
        assert!((area / (side * side) - 1.0).abs() < 0.01, "{zoom}%, {turn} degrees: {area}");
        for pixel in result.iter().filter(|p| p[3] > 0) {
            let expected = [200u16, 100, 50].map(|v| (v * u16::from(pixel[3]) / 255) as u8);
            assert!(pixel.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2), "{pixel:?}");
        }
        let middle = result[(240 + y) as usize * 480 + (240 + x) as usize];
        assert_eq!(middle, [200, 100, 50, 255]);
    }
    // Half a pixel to the side there is half a pixel left.
    let odd = pixels(&files::png(&files::painted(201, 201, |_, _| [255; 4]), 201), framing(10, 0, 0, 0));
    assert_eq!(odd[240 * 480 + 240], [255; 4]);
}

fn blinking() -> Vec<u8> {
    Gif::new(400, 300, &files::COLORS).fill(Frame::all(400, 300), 0).fill(Frame::all(400, 300), 1).file()
}

/// They cannot say themselves where they are clear, and one that can is ten times as large.
#[test]
fn an_animation_that_does_not_cover_the_screen_stays_small() {
    let shot = |media: Arc<Media>, background: Rgb, frame: u32| {
        let config = ScreenConfig { background, ..face(ScreenFace::Image) };
        Shot { media: Some(media), time: Duration::from_millis(100) * frame, ..Shot::new("", config, &[]) }
    };
    for turn in [0, 30] {
        let media = Arc::new(framed(&blinking(), framing(50, 20, 10, turn)));
        let whole = framed(&blinking(), framing(100, 0, 0, turn));
        assert!(media.stored() < 3 * whole.stored() && whole.stored() < 60_000);
        let mut renderer = Renderer::new();
        for (frame, color) in [(0, [255, 0, 0, 255]), (1, [0, 255, 0, 255])] {
            let picture = preview(&mut renderer, &shot(media.clone(), Rgb::new(0, 0, 200), frame));
            let near = |a: Pixel, b: Pixel| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4);
            assert!(near(picture[250 * 480 + 260], color) && picture[20 * 480 + 240] == [0, 0, 200, 255], "frame {frame}");
        }
        // On black there is nothing left to do for a frame. On any other colour there is.
        let ready = media.jpeg(0, Rgb::BLACK).unwrap();
        assert!(Arc::ptr_eq(ready, &renderer.render_jpeg(&shot(media.clone(), Rgb::BLACK, 0).input())));
        assert!(media.jpeg(0, Rgb::new(0, 0, 200)).is_none());
        // One that only leaves the corners free, which nobody sees, covers all there is.
        assert!(whole.jpeg(0, Rgb::WHITE).is_some());
    }
}

/// All frames lie in the same way, whatever part of the picture they change.
#[test]
fn frames_that_change_a_part_lie_where_the_first_one_does() {
    let small = Frame { left: 200, top: 0, width: 200, height: 150, ..Frame::all(0, 0) };
    let gif = Gif::new(400, 300, &files::COLORS).fill(Frame::all(400, 300), 0).fill(small, 2).file();
    for turn in [0, 90, 20] {
        let media = framed(&gif, framing(80, -30, 0, turn));
        let mut result = vec![[0; 4]; 480 * 480];
        assert!(media.read(1, &mut result));
        let (sin, cos) = f64::from(turn).to_radians().sin_cos();
        // The middle of each quarter, as seen from the middle of the picture.
        for (x, y, color) in [(-100.0, -75.0, 0), (100.0, -75.0, 2), (-100.0, 75.0, 0), (100.0, 75.0, 0)] {
            let scale = 480.0 / 300.0 * 0.8;
            let at = [(x * cos - y * sin) * scale + 210.0, (x * sin + y * cos) * scale + 240.0];
            let pixel = result[at[1] as usize * 480 + at[0] as usize];
            let Rgb { r, g, b } = files::COLORS[color];
            assert!(pixel.iter().zip([r, g, b, 255]).all(|(a, b)| a.abs_diff(b) <= 6), "{turn}, {x},{y}: {pixel:?}");
        }
    }
}

#[test]
fn no_framing_and_no_picture_is_too_odd() {
    let line = files::painted(4096, 1, |x, _| [x as u8, 9, 9, 255]);
    let odd = [
        files::png(&[1, 2, 3, 255], 1),
        files::png(&line, 4096),
        files::png(&line, 1),
        files::png(&files::painted(3, 2, |x, y| [80 * x as u8, 90 * y as u8, 0, 128]), 3),
        blinking(),
    ];
    let mut random = Random(2);
    for round in 0..if cfg!(debug_assertions) { 30 } else { 300 } {
        let far = |random: &mut Random| (random.next() >> (34 + random.below(28))) as i32 * [1, -1][random.below(2)];
        let framing = framing(random.next() as u16, far(&mut random), far(&mut random), random.next() as u16);
        for pixel in pixels(&odd[round % odd.len()], framing) {
            assert!(pixel[0].max(pixel[1]).max(pixel[2]) <= pixel[3], "{framing:?}: {pixel:?}");
        }
    }
    // So far away that nothing is left of it.
    assert!(pixels(&odd[4], framing(100, 5000, 0, 0)).iter().all(|pixel| pixel[3] == 0));
    assert!(pixels(&odd[4], framing(100, 0, -5000, 33)).iter().all(|pixel| pixel[3] == 0));
}

#[test]
fn a_stop_counts_here_too() {
    let stop = Stop::new();
    stop.request();
    assert_eq!(Loader.load_framed(&blinking(), framing(120, 0, 0, 7), &stop).err().as_deref(), Some("Stopped."));
}
