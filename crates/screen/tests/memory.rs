// SPDX-License-Identifier: GPL-3.0-or-later
//! How much memory pictures take, at the worst moment. A program of its own with a single test, so that nothing else is counted.
use std::{
    fs, panic,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use jpeg_encoder::SamplingFactor;
use nocue_core::{
    config::{ScreenConfig, ScreenFace, Slide},
    limit::Stop,
    screen::{Framing, MediaLoader, ScreenInput, ScreenRenderer, WallClock},
    sensor::{SensorSnapshot, ids},
};
use nocue_screen::{Loader, Renderer, designs};
use peak_alloc::PeakAlloc;

#[allow(dead_code)]
#[path = "../src/tests/files.rs"]
mod files;
use files::{COLORS, Frame, Gif, Random};

#[global_allocator]
static MEMORY: PeakAlloc = PeakAlloc;

/// The largest side an animation may have. A debug build takes minutes for that, so there it is half of it, and a quarter of the memory.
const SIDE: usize = if cfg!(debug_assertions) { 2048 } else { 4096 };
/// The largest square that a still may be, and again half of it.
const STILL: usize = if cfg!(debug_assertions) { 2549 } else { 5099 };
/// What decoding may need at any moment, in MB, on top of the file itself.
const LIMIT: f32 = if cfg!(debug_assertions) { 64.0 } else { 256.0 };

/// The loader survives a decoder that panics, but there should be none.
static PANICS: AtomicUsize = AtomicUsize::new(0);

/// The most memory in use during an action, in MB, beyond what was in use before it.
fn peak<T>(action: impl FnOnce() -> T) -> (T, f32, Duration) {
    let before = MEMORY.current_usage_as_mb();
    MEMORY.reset_peak_usage();
    let start = Instant::now();
    let result = action();
    (result, MEMORY.peak_usage_as_mb() - before, start.elapsed())
}

/// The largest pictures that are allowed, in the forms that take the most memory to unpack. One is missing, because nothing in Rust
/// writes it: an animation of lossy WebP with alpha. Measured by hand it takes 240 MB.
fn largest() -> Vec<(&'static str, Vec<u8>)> {
    let (side, still) = (SIDE, STILL);
    let film = {
        let clear = files::painted(side, side, |x, y| [(x >> 4) as u8, (y >> 4) as u8, 9, 128]);
        let frame = files::webp(&clear, side);
        files::animated_webp(side, side, &[(frame.clone(), 50), (frame, 50)])
    };
    let mut gif = Gif::new(side, side, &COLORS);
    for i in 0..3u8 {
        // Mostly small ones, or the file would be too large: this GIF is not compressed.
        let frame = if i == 0 { Frame::all(side, side / 2) } else { Frame { disposal: 3, ..Frame::all(300, 300) } };
        gif = gif.fill(frame, i);
    }
    let rgba = files::painted(still, still, |x, y| [(x >> 4) as u8, (y >> 4) as u8, ((x ^ y) >> 5) as u8, 255]);
    vec![
        ("PNG", files::png(&rgba, still)),
        ("JPEG", files::jpeg(&rgba, still)),
        (
            "progressive JPEG",
            files::jpeg_with(&rgba, still, |e| {
                e.set_progressive(true);
                e.set_sampling_factor(SamplingFactor::F_1_1);
            }),
        ),
        ("WebP", files::webp(&rgba, still)),
        ("animated WebP", film),
        ("GIF", gif.file()),
        ("GIF with many frames", files::plasma(if cfg!(debug_assertions) { 20 } else { 120 }, 4)),
    ]
}

#[test]
fn stays_within_its_memory() {
    let mut report = String::new();
    let mut note = |line: String| {
        println!("{line}");
        report += &(line + "\n");
    };

    let largest = largest();
    let slanted = Framing { zoom: 130, x: 40, y: -30, turn: 33 };
    let usual = largest.iter().map(|(name, file)| (name.to_string(), file, Framing::default()));
    for (name, file, framing) in usual.chain(largest.iter().map(|(name, file)| (format!("{name}, turned by 33 degrees"), file, slanted))) {
        let (media, most, time) = peak(|| Loader.load_framed(file, framing, &Stop::new()).unwrap());
        let kept = MEMORY.current_usage_as_mb();
        drop(media);
        let kept = kept - MEMORY.current_usage_as_mb();
        note(format!(
            "largest {name}: file {:.1} MB, peak {most:.0} MB, keeps {kept:.1} MB, {:.2} s",
            file.len() as f32 / 1048576.0,
            time.as_secs_f32()
        ));
        assert!(most < LIMIT, "{name}: {most} MB");
    }

    let print = panic::take_hook();
    panic::set_hook(Box::new(move |panic| {
        PANICS.fetch_add(1, Ordering::Relaxed);
        print(panic);
    }));
    // Whatever is wrong with a file, it must not make a decoder ask for more.
    let rounds = std::env::var("NOCUE_ROUNDS").map_or(if cfg!(debug_assertions) { 20 } else { 400 }, |rounds| rounds.parse().unwrap());
    for (kind, good) in files::small_files() {
        let mut random = Random(99 + kind.len() as u64);
        let ((), most, time) = peak(|| {
            for round in 0..rounds {
                let _ = Loader.load(&files::damaged(&good, round, &mut random), &Stop::new());
            }
        });
        note(format!("{rounds} damaged files, {kind}: peak {most:.0} MB, {:.1} s", time.as_secs_f32()));
        assert!(most < LIMIT, "{kind}: {most} MB");
    }
    assert_eq!(PANICS.load(Ordering::Relaxed), 0, "a decoder panicked");

    // Real files, read where they are: NOCUE_REAL_FILES=path|path
    let small = Framing { zoom: 70, ..Framing::default() };
    let real = std::env::var("NOCUE_REAL_FILES").unwrap_or_default();
    let framed = |path: &str| [Framing::default(), small, slanted].map(|framing| (path.to_string(), framing));
    for (path, framing) in real.split('|').filter(|path| !path.is_empty()).flat_map(framed) {
        let file = fs::read(path).unwrap();
        let (info, _, _) = peak(|| Loader.inspect(&file, &Stop::new()).unwrap());
        let (media, most, time) = peak(|| Loader.load_framed(&file, framing, &Stop::new()).unwrap());
        note(format!(
            "real file: {} bytes, {info:?}, {framing:?}, {:?}, peak {most:.1} MB, {:.3} s",
            file.len(),
            media.duration(),
            time.as_secs_f32()
        ));
        let sensors = SensorSnapshot { at: Duration::ZERO, values: [(ids::COOLANT.to_string(), 33.0)].into() };
        for show_reading in [false, true] {
            let config = ScreenConfig { face: ScreenFace::Image, show_reading, ..ScreenConfig::default() };
            let input = |time: Duration| ScreenInput {
                config: &config,
                sensors: &sensors,
                sensor_info: &[],
                media: Some(&media),
                clock: WallClock::default(),
                time,
                fahrenheit: false,
            };
            let (all, most, _) = peak(|| {
                let mut renderer = Renderer::new();
                let step = media.duration() / info.frame_count as u32;
                let mut times: Vec<f64> = (0..info.frame_count as u32)
                    .map(|n| {
                        let start = Instant::now();
                        renderer.render_jpeg(&input(step * n + step / 2));
                        start.elapsed().as_secs_f64() * 1000.0
                    })
                    .collect();
                times.sort_by(f64::total_cmp);
                times
            });
            note(format!(
                "  {} a reading, first round: median {:.1} ms, worst {:.1} ms, renderer {most:.1} MB",
                if show_reading { "with" } else { "without" },
                all[all.len() / 2],
                all[all.len() - 1]
            ));
        }
    }

    // The service runs for months.
    let config = |n: u64| ScreenConfig {
        face: [ScreenFace::Gauge, ScreenFace::Dual, ScreenFace::Clock, ScreenFace::Image][n as usize % 4],
        rotation: (n % 3 * 90) as u16,
        show_reading: true,
        ..ScreenConfig::default()
    };
    let media = Loader.load(&files::plasma(4, 4), &Stop::new()).unwrap();
    let (mut renderer, mut designer) = (Renderer::new(), Renderer::new());
    let mut render = |from: u64, to: u64, film_only: bool| {
        for n in from..to {
            let coolant = if film_only { n } else { n % 37 };
            let values = [(ids::COOLANT.to_string(), 20.0 + coolant as f64), (ids::CPU_TEMPERATURE.to_string(), 40.0 + (n % 53) as f64)];
            let sensors = SensorSnapshot { at: Duration::from_secs(n), values: values.into() };
            let config =
                if film_only { ScreenConfig { face: ScreenFace::Image, show_reading: true, ..ScreenConfig::default() } } else { config(n) };
            let input = ScreenInput {
                config: &config,
                sensors: &sensors,
                sensor_info: &[],
                media: Some(&media),
                clock: WallClock { second: (n % 60) as u8, ..WallClock::default() },
                time: Duration::from_secs(n),
                fahrenheit: false,
            };
            renderer.render_jpeg(&input);
            if n % 5 == 0 {
                renderer.render_pixels(&input);
            }
        }
        MEMORY.current_usage_as_mb()
    };
    // Designs too, which keep more: what is written, the last minutes, and the frames of a movement.
    drop(largest);
    let designs = designs();
    let before = MEMORY.current_usage_as_mb();
    let mut show = |from: u64, to: u64| {
        for n in from..to {
            let slides = designs.iter().skip(n as usize / 40 % designs.len()).take(2).map(|design| Slide {
                seconds: 3,
                screen: ScreenConfig { face: ScreenFace::Design, design: design.clone(), ..ScreenConfig::default() },
            });
            let config = ScreenConfig { face: ScreenFace::Slides, slides: slides.collect(), ..ScreenConfig::default() };
            let (at, value) = (Duration::from_millis(n * 250), |step: u64| 30.0 + (n / 4 * step % 61) as f64);
            let ids = [ids::COOLANT, ids::CPU_TEMPERATURE, ids::GPU_TEMPERATURE, ids::CPU_LOAD, ids::GPU_LOAD];
            let values = ids.iter().zip([1, 7, 11, 13, 17]).map(|(id, step)| (id.to_string(), value(step))).collect();
            let sensors = SensorSnapshot { at: Duration::from_secs(n / 4), values };
            let input = ScreenInput {
                config: &config,
                sensors: &sensors,
                sensor_info: &[],
                media: None,
                clock: WallClock { second: (n / 4 % 60) as u8, ..WallClock::default() },
                time: at,
                fahrenheit: false,
            };
            designer.render_jpeg(&input);
        }
        MEMORY.current_usage_as_mb() - before
    };
    let start = show(0, 800);
    let end = show(800, if cfg!(debug_assertions) { 1000 } else { 4000 });
    note(format!("a renderer with designs: {start:.1} MB after 800 pictures, {end:.1} MB later on"));
    assert!(end - start < 5.0 && end < 20.0, "{start} MB grew to {end} MB");

    let start = render(0, 100, false);
    let end = render(100, if cfg!(debug_assertions) { 160 } else { 2100 }, false);
    note(format!("a renderer changing faces: {start:.1} MB after 100 pictures, {end:.1} MB later on"));
    assert!((end - start).abs() < 1.0, "{start} MB grew to {end} MB");

    // Switching faces clears the animation cache. Keep one film playing while the number changes every second.
    let start = render(0, 32, true);
    let end = render(32, 96, true);
    note(format!("one animation with changing readings: {start:.1} MB after 32 pictures, {end:.1} MB later on"));
    assert!((end - start).abs() < 0.5, "{start} MB grew to {end} MB");

    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/screen-rust");
    fs::create_dir_all(&folder).unwrap();
    // The numbers of a debug build must not replace the real ones.
    fs::write(folder.join(if cfg!(debug_assertions) { "memory-debug.txt" } else { "memory.txt" }), report).unwrap();
}
