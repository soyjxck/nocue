// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use jpeg_encoder::SamplingFactor;
use nocue_core::{
    color::Rgb,
    limit::Stop,
    screen::{Framing, MediaInfo, MediaLoader, ScreenMedia},
};

use super::{
    files::{
        self, BLUE, COLORS, Frame, GREEN, Gif, RED, Random, animated_webp, damaged, from_hex, jpeg, jpeg_with, painted, png, png_with,
        small_files, stripes, webp,
    },
    pictures,
};
use crate::{Loader, canvas::Pixel, load, media::Media};

/// Loading and inspecting must always agree.
pub fn load(file: &[u8]) -> Result<(MediaInfo, Media), String> {
    let result = load::read(file, Framing::default(), &Stop::new(), 96 << 20);
    let info = Loader.inspect(file, &Stop::new());
    assert_eq!(result.as_ref().map(|(info, _)| *info).map_err(Clone::clone), info);
    if let Ok((info, media)) = &result {
        assert_eq!(info.frame_count, media.frame_count());
    }
    result
}

fn refused(file: &[u8]) -> String {
    let message = load(file).err().expect("should have been refused");
    assert!(message.ends_with('.'), "{message}");
    message
}

fn frame(media: &Media, index: usize) -> Vec<Pixel> {
    let mut pixels = vec![[9; 4]; 480 * 480];
    assert!(media.read(index, &mut pixels));
    pixels
}

fn near(expected: Pixel, actual: Pixel, place: &str) {
    let off = expected.iter().zip(actual).map(|(a, b)| a.abs_diff(b)).max().unwrap();
    assert!(off <= 14, "{place}: expected {expected:?}, got {actual:?}");
}

#[test]
fn takes_the_square_in_the_middle() {
    let _alone = super::alone();
    let gif = |width: usize, height: usize| {
        Gif::new(width, height, &COLORS)
            .frame(Frame::all(width, height), |x, y| (if width > height { x * 3 / width } else { y * 3 / height }) as u8)
            .file()
    };
    type Write<'a> = &'a dyn Fn(&[u8], usize) -> Vec<u8>;
    let progressive = |rgba: &[u8], width: usize| jpeg_with(rgba, width, |e| e.set_progressive(true));
    let full_color = |rgba: &[u8], width: usize| jpeg_with(rgba, width, |e| e.set_sampling_factor(SamplingFactor::F_1_1));
    let cases: [(usize, usize, Write<'_>); 11] = [
        (900, 300, &png),
        (300, 900, &png),
        (30, 10, &png),
        (900, 300, &jpeg),
        (300, 900, &progressive),
        (2049, 683, &jpeg),
        (1001, 333, &full_color),
        (300, 900, &webp),
        (1200, 400, &webp),
        (900, 300, &|_, width| gif(width, 300)),
        (299, 901, &|_, width| gif(width, 901)),
    ];
    for (width, height, write) in cases {
        let (info, media) = load(&write(&stripes(width, height), width)).unwrap();
        assert_eq!(info, MediaInfo { width: width as u32, height: height as u32, frame_count: 1 });
        assert_eq!((media.frame_count(), media.duration()), (1, Duration::ZERO));
        let pixels = frame(&media, 0);
        for (x, y) in [(40, 40), (440, 40), (240, 240), (40, 440), (440, 440)] {
            near(GREEN, pixels[y * 480 + x], &format!("{width} x {height} at {x},{y}"));
        }
    }
}

#[test]
fn reads_every_kind_of_each_format() {
    let middle = |file: &[u8]| {
        let (_, media) = load(file).unwrap();
        let pixels = frame(&media, 0);
        [pixels[240 * 480 + 120], pixels[240 * 480 + 360]]
    };
    let two = |a: &[u8], b: &[u8]| -> Vec<u8> { (0..64 * 64).flat_map(|i| if i % 64 < 32 { a.to_vec() } else { b.to_vec() }).collect() };
    use png::ColorType::*;
    assert_eq!(middle(&png_with(&two(&[200], &[30]), 64, Grayscale, |_| {})), [[200, 200, 200, 255], [30, 30, 30, 255]]);
    assert_eq!(middle(&png_with(&two(&[200, 255], &[200, 51]), 64, GrayscaleAlpha, |_| {})), [[200, 200, 200, 255], [40, 40, 40, 51]]);
    assert_eq!(middle(&png_with(&two(&[1, 2, 3], &[7, 8, 9]), 64, Rgb, |_| {})), [[1, 2, 3, 255], [7, 8, 9, 255]]);
    assert_eq!(middle(&png(&two(&[255, 0, 0, 0], &[255, 100, 0, 102]), 64)), [[0; 4], [102, 40, 0, 102]]);
    let palette = png_with(&two(&[0], &[1]), 64, Indexed, |info| {
        info.palette = Some(vec![9, 8, 7, 100, 200, 50].into());
        info.trns = Some(vec![255, 0].into());
    });
    assert_eq!(middle(&palette), [[9, 8, 7, 255], [0; 4]]);
    let deep: Vec<u8> = two(&[200, 1], &[30, 255]);
    let deep = png_with(&deep, 128, Grayscale, |info| (info.width, info.bit_depth) = (64, png::BitDepth::Sixteen));
    assert_eq!(middle(&deep), [[200, 200, 200, 255], [30, 30, 30, 255]]);

    let (info, media) = load(&from_hex(files::INTERLACED_PNG)).unwrap();
    assert_eq!((info.width, info.height), (48, 48));
    let pixels = frame(&media, 0);
    for (x, y, color) in
        [(120, 120, [255, 255, 128, 255]), (360, 120, [0, 255, 128, 255]), (120, 360, [255, 0, 128, 255]), (360, 360, [0, 0, 128, 255])]
    {
        assert_eq!(pixels[y * 480 + x], color, "{x},{y}");
    }

    let grey = |v: u8| [v, v, v, 255];
    let mut file = Vec::new();
    jpeg_encoder::Encoder::new(&mut file, 95).encode(&two(&[200], &[30]), 64, 64, jpeg_encoder::ColorType::Luma).unwrap();
    for (expected, actual) in [grey(200), grey(30)].into_iter().zip(middle(&file)) {
        near(expected, actual, "grey JPEG");
    }
    for kind in [jpeg_encoder::ColorType::Cmyk, jpeg_encoder::ColorType::CmykAsYcck] {
        let mut file = Vec::new();
        jpeg_encoder::Encoder::new(&mut file, 95).encode(&two(&[0, 255, 255, 0], &[255, 0, 0, 0]), 64, 64, kind).unwrap();
        // Printers' colours: what matters is that they come out as colours at all.
        let [left, right] = middle(&file);
        assert!(left[0].abs_diff(right[0]) > 100 && left[3] == 255, "{kind:?}: {left:?} {right:?}");
    }

    let (_, media) = load(&from_hex(files::LOSSY_WEBP)).unwrap();
    near(GREEN, frame(&media, 0)[240 * 480 + 240], "lossy WebP");
    let (_, media) = load(&from_hex(files::LOSSY_WEBP_WITH_ALPHA)).unwrap();
    near(GREEN, frame(&media, 0)[240 * 480 + 240], "lossy WebP with alpha");
}

/// As old programs write them: every eighth row first, and four colours that belong to the frame.
#[test]
fn reads_interlaced_gifs() {
    let rows = (0..64).step_by(8).chain((4..64).step_by(8)).chain((2..64).step_by(4)).chain((1..64).step_by(2));
    let places: Vec<u8> = rows.flat_map(|y| (0..64).map(move |x| x / 32 + y / 32 * 2)).collect();
    let colors = [RED, GREEN, BLUE, [255; 4]];
    let palette = colors.iter().flat_map(|color| color[..3].to_vec()).collect();
    let picture =
        gif::Frame { width: 64, height: 64, interlaced: true, palette: Some(palette), buffer: places.into(), ..Default::default() };
    let mut file = Vec::new();
    gif::Encoder::new(&mut file, 64, 64, &[]).unwrap().write_frame(&picture).unwrap();
    let pixels = frame(&load(&file).unwrap().1, 0);
    for (i, pixel) in pixels.into_iter().enumerate() {
        let (x, y) = (i % 480, i / 480);
        // Not next to the edges between the colours, which are smoothed.
        if x.abs_diff(240) > 16 && y.abs_diff(240) > 16 {
            assert_eq!(pixel, colors[x / 240 + y / 240 * 2], "{x},{y}");
        }
    }
}

/// What came out of the loader before pictures could be moved and zoomed: noise shows the smallest difference.
#[test]
fn the_usual_framing_changes_nothing() {
    let _alone = super::alone();
    let noise = |width: usize, height: usize, alpha: bool| -> Vec<u8> {
        let mut random = Random((width * 7919 + height) as u64);
        let mut pixels: Vec<u8> = (0..width * height * 4).map(|_| random.next() as u8).collect();
        if !alpha {
            pixels.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        pixels
    };
    let turned = |orientation: u8| {
        let icc = files::wide_profile();
        jpeg_with(&noise(640, 471, false), 640, |e| {
            e.add_app_segment(1, files::exif(orientation)).unwrap();
            e.add_icc_profile(&icc).unwrap();
        })
    };
    let gif = Gif::new(333, 271, &COLORS)
        .frame(Frame::all(333, 271), |x, y| ((x * 7 + y * 13 + x * y / 5) % 6) as u8)
        .frame(Frame { left: 20, top: 40, width: 200, height: 150, disposal: 3, ..Frame::all(0, 0) }, |x, y| ((x + y * y) % 6) as u8)
        .file();
    let cases = [
        ("wide", png(&noise(901, 333, false), 901)),
        ("high", png(&noise(334, 1001, true), 334)),
        ("small", png(&noise(100, 57, true), 100)),
        ("same size", png(&noise(480, 480, true), 480)),
        ("large", png(&noise(2000, 1131, false), 2000)),
        ("turned 3", turned(3)),
        ("turned 6", turned(6)),
        ("turned 7", turned(7)),
        ("webp", webp(&noise(700, 511, true), 700)),
        ("gif", gif),
    ];
    let mut found = Vec::new();
    for (name, file) in &cases {
        let (_, media) = load(file).unwrap();
        // FNV-1a.
        let mut print = 0xCBF2_9CE4_8422_2325u64;
        for i in 0..media.frame_count() {
            for byte in frame(&media, i).as_flattened() {
                print = (print ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01B3);
            }
        }
        found.push((*name, print));
    }
    let before = [
        ("wide", 1_555_572_055_348_426_119),
        ("high", 5_648_518_633_009_115_920),
        ("small", 2_519_503_222_785_933_656),
        ("same size", 12_246_844_367_441_952_304),
        ("large", 12_839_755_831_759_767_755),
        ("turned 3", 17_639_135_526_100_758_402),
        ("turned 6", 5_015_454_203_720_552_242),
        ("turned 7", 7_341_557_508_365_557_550),
        ("webp", 2_439_401_941_288_007_984),
        ("gif", 12_671_590_390_301_012_888),
    ];
    assert_eq!(found, before);
}

#[test]
fn keeps_fine_detail_without_making_patterns() {
    // Stripes one pixel wide must become an even grey when they are too fine to show.
    let (_, media) = load(&png(&painted(1200, 1200, |x, _| if x % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] }), 1200)).unwrap();
    let pixels = frame(&media, 0);
    for x in 20..460 {
        assert!((118..=137).contains(&pixels[240 * 480 + x][1]), "{x}: {:?}", pixels[240 * 480 + x]);
    }
    // At its own size nothing may change at all.
    let busy = pictures::busy();
    let (_, media) = load(&png(busy.as_flattened(), 480)).unwrap();
    assert!(frame(&media, 0) == busy);
}

#[test]
fn photos_are_shown_upright() {
    for orientation in 1..=8u8 {
        // Where each quarter of the upright picture is stored, by the definition in the Exif standard.
        let stored = |x: usize, y: usize| match orientation {
            1 => (x, y),
            2 => (1 - x, y),
            3 => (1 - x, 1 - y),
            4 => (x, 1 - y),
            5 => (y, x),
            6 => (y, 1 - x),
            7 => (1 - y, 1 - x),
            _ => (1 - y, x),
        };
        let quarters = [RED, GREEN, BLUE, [255; 4]];
        let picture = painted(640, 480, |x, y| quarters[(0..4).find(|i| stored(i % 2, i / 2) == (x / 320, y / 240)).unwrap()]);
        let as_jpeg = jpeg_with(&picture, 640, |e| e.add_app_segment(1, files::exif(orientation)).unwrap());
        let as_png =
            png_with(&picture, 640, png::ColorType::Rgba, |info| info.exif_metadata = Some(files::exif(orientation)[6..].to_vec().into()));
        for file in [as_jpeg, as_png] {
            let (info, media) = load(&file).unwrap();
            assert_eq!((info.width, info.height), if orientation < 5 { (640, 480) } else { (480, 640) });
            let pixels = frame(&media, 0);
            for (i, color) in quarters.into_iter().enumerate() {
                near(color, pixels[(120 + i / 2 * 240) * 480 + 120 + i % 2 * 240], &format!("orientation {orientation}, quarter {i}"));
            }
        }
    }
}

#[test]
fn colour_profiles_are_respected() {
    // This is what a phone writes for the reddest red of an ordinary screen.
    let picture = painted(500, 500, |_, _| [234, 51, 35, 255]);
    let with = |icc: Vec<u8>| {
        let png = png_with(&picture, 500, png::ColorType::Rgba, |info| info.icc_profile = Some(icc.clone().into()));
        [png, jpeg_with(&picture, 500, |e| e.add_icc_profile(&icc).unwrap())]
    };
    for file in with(files::wide_profile()) {
        near(RED, frame(&load(&file).unwrap().1, 0)[240 * 480 + 240], "wide profile");
    }
    for icc in [files::plain_profile(), b"nonsense".to_vec(), files::wide_profile()[..200].to_vec()] {
        for file in with(icc) {
            near([234, 51, 35, 255], frame(&load(&file).unwrap().1, 0)[240 * 480 + 240], "plain or broken profile");
        }
    }
}

#[test]
fn refuses_what_is_too_large_before_decoding_it() {
    let _alone = super::alone();
    let start = Instant::now();
    let mut huge = png(pictures::solid(Rgb::WHITE).as_flattened(), 480);
    huge.resize(load::MAX_FILE + 1, 0);
    assert!(refused(&huge).contains("33 MB"));
    for file in files::heads(6000, 5000) {
        let message = refused(&file);
        assert!(message.contains("6000 x 5000 ") && message.contains("26 megapixels"), "{message}");
    }

    let gif = |side: usize, frames: usize| {
        let mut gif = Gif::new(side, side, &COLORS);
        for i in 0..frames {
            gif = gif.fill(Frame::all(1, 1), (i % 6) as u8);
        }
        gif.file()
    };
    assert!(refused(&gif(8, 601)).contains("601 frames"));
    assert!(refused(&gif(5000, 2)).contains("5000 x 5000 "));
    // A few hundred bytes that would unpack to half a gigapixel.
    assert!(refused(&gif(4096, 30)).contains("too large"));
    // The same with frames far larger than the picture.
    let mut wide = Gif::new(8, 8, &COLORS);
    for _ in 0..2 {
        wide = wide.fill(Frame::all(8, 8), 1);
    }
    let mut wide = wide.file();
    for at in 0..wide.len() - 10 {
        if wide[at..at + 10] == [0x2C, 0, 0, 0, 0, 8, 0, 8, 0, 0] {
            wide[at + 5..at + 9].copy_from_slice(&[0xFF; 4]);
        }
    }
    assert!(refused(&wide).contains("too large"));
    assert!(start.elapsed() < Duration::from_secs(if cfg!(debug_assertions) { 20 } else { 4 }), "{:?}", start.elapsed());
}

#[test]
fn takes_the_photos_of_a_phone() {
    let _alone = super::alone();
    // 24 megapixels. The middle is bright, and what is cut off on both sides is dark. Grey takes a quarter of the memory.
    let mut file = Vec::new();
    let photo: Vec<u8> = (0..6000 * 4000).map(|i| if (1000..5000).contains(&(i % 6000)) { 200 } else { 0 }).collect();
    jpeg_encoder::Encoder::new(&mut file, 95).encode(&photo, 6000, 4000, jpeg_encoder::ColorType::Luma).unwrap();
    drop(photo);
    let (info, media) = load(&file).unwrap();
    assert_eq!((info.width, info.height, info.frame_count), (6000, 4000, 1));
    for at in [240 * 480 + 240, 240 * 480 + 4, 240 * 480 + 475] {
        near([200, 200, 200, 255], frame(&media, 0)[at], "a photo");
    }
    // A panorama: only its middle is ever shown.
    let (info, _) = load(&png(&vec![255; 9000 * 200 * 4], 9000)).unwrap();
    assert_eq!((info.width, info.height), (9000, 200));
}

/// The decoder would unpack each of these before noticing, and ask for up to 800 MB to do so.
#[test]
fn refuses_webp_files_that_lie_about_their_size() {
    let small = from_hex(files::LOSSY_WEBP);
    let lie = |file: &[u8], name: &[u8]| {
        let mut file = file.to_vec();
        let at = file.windows(4).position(|w| w == name).unwrap() + 8;
        let size: (usize, &[u8]) = if name == b"VP8 " { (6, &[0xFF, 0x3F, 0xFF, 0x3F]) } else { (1, &[0xFF, 0xFF, 0xFF, 0x0F]) };
        file[at + size.0..at + size.0 + 4].copy_from_slice(size.1);
        file
    };
    let lossless = webp(&stripes(90, 30), 90);
    let damaged = "This picture is damaged or incomplete. Save it again or choose another one.";
    for (still, name) in [(small, b"VP8 "), (lossless, b"VP8L")] {
        assert!(refused(&lie(&still, name)).contains("16384 x 16384") || refused(&lie(&still, name)).contains("16383 x 16383"));
        let animated = animated_webp(90, 30, &[(still.clone(), 50), (still.clone(), 50)]);
        assert_eq!(load(&animated).unwrap().0.frame_count, 2);
        assert_eq!(refused(&lie(&animated, name)), damaged);
    }
    assert_eq!(refused(&lie(&from_hex(files::LOSSY_WEBP_WITH_ALPHA), b"VP8 ")), damaged);
}

#[test]
fn refuses_an_animation_that_would_take_too_much_memory() {
    let file = files::plasma(3, 4);
    let read = |most: usize| load::read(&file, Framing::default(), &Stop::new(), most).map(|(_, media)| media.stored());
    let stored = read(usize::MAX).unwrap();
    assert_eq!(read(stored), Ok(stored));
    assert!(read(stored - 1).unwrap_err().contains("too large"));
    // Far less than the 900 KB a frame has as pixels.
    assert!((3 * 5_000..3 * 400_000).contains(&stored), "{stored}");
}

#[test]
fn refuses_what_is_not_a_picture() {
    assert!(refused(b"").contains("empty"));
    let zeros = [0; 5000];
    for file in [
        b"hello".as_slice(),
        b"%PDF-1.7",
        b"<svg xmlns='http://www.w3.org/2000/svg'/>",
        &[0],
        &[0xFF, 0xD8],
        &zeros,
        b"RIFF\0\0\0\0WAVEfmt ",
        b"BM",
    ] {
        assert!(refused(file).contains("PNG, JPEG, WebP or GIF"));
    }
    let heads: [&[u8]; 6] = [
        b"GIF89a",
        b"GIF89a\x08\0\x08\0\0\0\0;",
        b"\x89PNG\r\n\x1a\n",
        b"\x89PNG\r\n\x1a\n\0\0",
        &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16],
        b"RIFF\0\0\0\0WEBPVP8 ",
    ];
    for file in heads {
        assert!(refused(file).contains("damaged"));
    }
}

#[test]
fn refuses_stills_that_were_cut_short() {
    let picture = pictures::landscape();
    let rgba = picture.as_flattened();
    let progressive = jpeg_with(rgba, 480, |e| e.set_progressive(true));
    for file in
        [png(rgba, 480), jpeg(rgba, 480), progressive, webp(rgba, 480), from_hex(files::LOSSY_WEBP), from_hex(files::INTERLACED_PNG)]
    {
        load(&file).unwrap();
        for part in [2, 10, 30, 50, 70, 90] {
            refused(&file[..file.len() * part / 100]);
        }
    }
}

/// Whatever is in the file, it is loaded or refused, and that does not take long. Before a decoder is updated, try many more:
/// `NOCUE_ROUNDS=20000 cargo test --release -p nocue-screen damaged`.
#[test]
fn survives_damaged_files() {
    let _alone = super::alone();
    let rounds = std::env::var("NOCUE_ROUNDS").map_or(if cfg!(debug_assertions) { 60 } else { 600 }, |rounds| rounds.parse().unwrap());
    let try_all = |kind: &str, good: &[u8]| {
        let mut random = Random((kind.len() + rounds) as u64);
        let (mut slowest, mut loaded) = (Duration::ZERO, 0);
        for round in 0..rounds {
            let bad = damaged(good, round, &mut random);
            let start = Instant::now();
            if let Ok((_, media)) = load::read(&bad, Framing::default(), &Stop::new(), 96 << 20) {
                frame(&media, media.frame_count() - 1);
                loaded += 1;
            }
            slowest = slowest.max(start.elapsed());
        }
        println!("{kind}: {rounds} damaged files, {loaded} could still be loaded, slowest {slowest:?}");
        assert!(slowest < Duration::from_secs(20), "{kind}: {slowest:?}");
    };
    // Two at a time: a damaged file may say that it is as large as a picture can be, and be believed for a while.
    let files = Mutex::new(small_files());
    let next = || files.lock().unwrap().pop();
    thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                while let Some((kind, good)) = next() {
                    try_all(kind, &good);
                }
            });
        }
    });
}

#[test]
fn an_animation_that_was_cut_short_plays_the_frames_that_are_there() {
    let mut gif = Gif::new(480, 480, &COLORS);
    for color in 0..4 {
        gif = gif.fill(Frame::all(480, 480), color);
    }
    let gif = gif.file();
    let picture = |color: Pixel| webp(&painted(90, 30, |x, y| if (x + y) % 2 == 0 { color } else { [0, 0, 0, 255] }), 90);
    let film = animated_webp(90, 30, &[RED, GREEN, BLUE, [255; 4]].map(|color| (picture(color), 100)));
    for file in [gif, film] {
        assert_eq!(load(&file).unwrap().0.frame_count, 4);
        // In the middle of the third frame.
        let (info, media) = load(&file[..file.len() * 5 / 8]).unwrap();
        assert_eq!((info.frame_count, media.duration()), (2, Duration::from_millis(200)));
        let second = frame(&media, 1)[240 * 480 + 240];
        assert!(second[1] > 100 && second[0] < 60, "{second:?}");
        // Only the first frame is whole: a still.
        let (info, media) = load(&file[..file.len() * 3 / 8]).unwrap();
        assert_eq!((info.frame_count, media.duration()), (1, Duration::ZERO));
        refused(&file[..file.len() / 8]);
    }
}

#[test]
fn follows_the_timing_in_the_file() {
    let mut gif = Gif::new(8, 8, &COLORS);
    // In hundredths of a second. Like browsers, 0 and 1 mean 100 ms.
    for delay in [5, 0, 1, 2, 20] {
        gif = gif.fill(Frame { delay, ..Frame::all(8, 8) }, 0);
    }
    let (_, media) = load(&gif.file()).unwrap();
    let ms = Duration::from_millis;
    assert_eq!((media.frame_count(), media.duration()), (5, ms(470)));
    let cases = [
        (0, 0, 50),
        (49, 0, 1),
        (50, 1, 100),
        (149, 1, 1),
        (150, 2, 100),
        (250, 3, 20),
        (269, 3, 1),
        (270, 4, 200),
        (469, 4, 1),
        (470, 0, 50),
        (470 * 1000 + 260, 3, 10),
    ];
    for (time, frame, left) in cases {
        assert_eq!(media.at(ms(time)), (frame, ms(left)), "{time}");
    }
    // Between the milliseconds too, never zero, and after years of running.
    assert_eq!(media.at(ms(50) - Duration::from_nanos(1)), (0, Duration::from_nanos(1)));
    assert!(media.at(Duration::MAX).1 > Duration::ZERO);
}

/// Random animations, compared with a compositor that follows the GIF standard step by step.
#[test]
fn follows_disposal_and_transparency() {
    const CELLS: usize = 15;
    const CELL: usize = 32;
    for seed in 1..=8 {
        let mut random = Random(seed);
        let mut gif = Gif::new(480, 480, &COLORS);
        let mut canvas = [None; CELLS * CELLS];
        let mut expected = Vec::new();
        for f in 0..9 {
            let whole = f == 0 && seed % 2 == 0;
            let (x, y) = if whole { (0, 0) } else { (random.below(CELLS - 2), random.below(CELLS - 2)) };
            let (w, h) = if whole { (CELLS, CELLS) } else { (1 + random.below(CELLS - x), 1 + random.below(CELLS - y)) };
            let disposal = 1 + random.below(3) as u8;
            let transparent = (random.below(3) > 0).then(|| random.below(6) as u8);
            let cells: Vec<u8> = (0..w * h).map(|_| random.below(6) as u8).collect();
            let place = Frame { left: x * CELL, top: y * CELL, width: w * CELL, height: h * CELL, delay: 10, disposal, transparent };
            gif = gif.frame(place, |x, y| cells[y / CELL * w + x / CELL]);

            let before = canvas;
            for (i, color) in cells.iter().enumerate().filter(|(_, color)| Some(**color) != transparent) {
                canvas[(y + i / w) * CELLS + x + i % w] = Some(COLORS[usize::from(*color)]);
            }
            expected.push(canvas);
            match disposal {
                2 => (0..w * h).for_each(|i| canvas[(y + i / w) * CELLS + x + i % w] = None),
                3 => canvas = before,
                _ => {}
            }
        }
        let (_, media) = load(&gif.file()).unwrap();
        assert_eq!(media.frame_count(), expected.len());
        for (f, cells) in expected.iter().enumerate() {
            let pixels = frame(&media, f);
            for (i, color) in cells.iter().enumerate() {
                let want = color.map_or([0; 4], |c: Rgb| [c.r, c.g, c.b, 255]);
                let at = (i / CELLS * CELL + 16) * 480 + i % CELLS * CELL + 16;
                near(want, pixels[at], &format!("seed {seed}, frame {f}, cell {},{}", i % CELLS, i / CELLS));
            }
        }
    }
}

#[test]
fn plays_animated_webp() {
    for side in [480, 1200] {
        let dot = |color: Pixel| {
            let middle = side as f32 / 2.0;
            webp(
                &painted(side, side, |x, y| if (x as f32 - middle).hypot(y as f32 - middle) < middle / 2.0 { color } else { [0; 4] }),
                side,
            )
        };
        let file = animated_webp(side, side, &[(dot(RED), 70), (dot(BLUE), 5), (dot(GREEN), 130)]);
        let (info, media) = load(&file).unwrap();
        assert_eq!(info, MediaInfo { width: side as u32, height: side as u32, frame_count: 3 });
        assert_eq!(media.duration(), Duration::from_millis(300));
        let last = frame(&media, 2);
        assert_eq!((last[240 * 480 + 240], last[10 * 480 + 10]), (GREEN, [0; 4]));
    }
}

/// Also in a build in which another crate has turned on the parts of the decoder that contain it.
#[test]
fn no_unsafe_code_reads_a_jpeg() {
    let options = crate::jpeg::reading();
    assert!(![options.use_avx2(), options.use_avx(), options.use_sse41(), options.use_sse3(), options.use_sse2()].contains(&true));
}

#[test]
fn a_stop_ends_loading_at_once() {
    let _alone = super::alone();
    let requested = Stop::new();
    requested.request();
    for (kind, file) in small_files() {
        assert_eq!(Loader.load(&file, &requested).err().as_deref(), Some("Stopped."), "{kind}");
    }
    // All of it takes several times as long as this may.
    let file = files::plasma(60, 4);
    let attempt = |_| {
        let (stop, (started, has_started)) = (Stop::new(), mpsc::channel());
        thread::scope(|s| {
            let loading = s.spawn(|| {
                started.send(()).unwrap();
                Loader.inspect(&file, &stop)
            });
            has_started.recv().unwrap();
            thread::sleep(Duration::from_millis(60));
            let start = Instant::now();
            stop.request();
            assert_eq!(loading.join().unwrap(), Err("Stopped.".into()));
            start.elapsed()
        })
    };
    // Other programs may keep this PC busy, but hardly five times in a row.
    let fastest = (0..5).map(attempt).min().unwrap();
    assert!(fastest < Duration::from_millis(100), "{fastest:?}");
}
