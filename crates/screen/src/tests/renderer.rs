// SPDX-License-Identifier: GPL-3.0-or-later
use std::{any::Any, collections::HashSet, sync::Arc, time::Duration};

use nocue_core::{
    color::Rgb,
    config::{ScreenConfig, ScreenFace},
    screen::{MAX_SCREEN_JPEG, ScreenInput, ScreenMedia, ScreenRenderer, WallClock},
    sensor::{SensorInfo, SensorKind, SensorSnapshot, ids},
};
use zune_jpeg::{JpegDecoder, zune_core::bytestream::ZCursor};

use super::{
    files::{self, Random},
    gallery::{self, CLOCK, Shot, face, preview},
    pictures,
};
use crate::{Loader, Renderer, canvas::Pixel, clock::Clock, dial::Dial, jpeg, media::Media, scene::Face, shade};
use nocue_core::{limit::Stop, screen::MediaLoader};

const COOLANT: &str = ids::COOLANT;

fn at(config: ScreenConfig, seconds: f64, values: &[(&str, f64)]) -> Shot {
    let mut shot = Shot::new("", config, values);
    shot.time = Duration::from_secs_f64(seconds);
    shot.sensors.at = shot.time.saturating_sub(Duration::from_millis(300));
    shot
}

fn gauge(seconds: f64, value: f64) -> Shot {
    at(face(ScreenFace::Gauge), seconds, &[(COOLANT, value)])
}

fn image() -> ScreenConfig {
    face(ScreenFace::Image)
}

fn dial(renderer: &mut Renderer, shot: &Shot) -> Dial {
    match renderer.compose(&shot.input()).face {
        Face::Gauge(dial) | Face::Image { reading: Some(dial), .. } => dial,
        other => panic!("{other:?}"),
    }
}

fn shown(renderer: &mut Renderer, seconds: f64, value: f64) -> i32 {
    dial(renderer, &gauge(seconds, value)).value.unwrap().parse().unwrap()
}

fn load(file: &[u8]) -> Arc<dyn ScreenMedia> {
    Loader.load(file, &Stop::new()).unwrap()
}

fn everything() -> Vec<Shot> {
    [gallery::gauges(), gallery::duals(), gallery::clocks(), gallery::images()].concat()
}

#[test]
fn everything_stays_inside_the_circle() {
    for shot in [gallery::gauges(), gallery::duals(), gallery::clocks()].concat() {
        let picture = preview(&mut Renderer::new(), &shot);
        // Near the rim there is nothing but the background and the light around an arc.
        for step in 0..720 {
            let (sin, cos) = (step as f32 / 2.0).to_radians().sin_cos();
            let (x, y) = ((240.0 + 232.0 * cos) as usize, (240.0 + 232.0 * sin) as usize);
            let [r, g, b, _] = picture[y * 480 + x];
            assert!(shade::contrast(Rgb::new(r, g, b), shot.config.background) < 2.0, "{} at {x},{y}", shot.name);
        }
    }
}

#[test]
fn the_preview_is_round_and_premultiplied() {
    let mut renderer = Renderer::new();
    for shot in everything() {
        assert_eq!(renderer.render_pixels(&shot.input()).len(), 480 * 480 * 4);
        let picture = preview(&mut renderer, &shot);
        assert!(picture.iter().all(|[r, g, b, a]| r.max(g).max(b) <= a), "{}: colour above alpha", shot.name);
        assert_eq!((picture[0], picture[480 * 480 - 1]), ([0; 4], [0; 4]));
        assert_eq!(picture[240 * 480 + 240][3], 255);
        // As many pixels as a circle has.
        let solid = picture.iter().map(|p| f64::from(p[3]) / 255.0).sum::<f64>();
        assert!((solid / (std::f64::consts::PI * 240.0 * 240.0) - 1.0).abs() < 0.001, "{solid}");
    }
}

#[test]
fn the_screen_gets_plain_baseline_jpeg_that_fits() {
    let mut random = Random(1);
    let noise: Vec<Pixel> = (0..480 * 480).map(|_| [random.next() as u8, random.next() as u8, random.next() as u8, 255]).collect();
    let mut renderer = Renderer::new();
    let mut pictures: Vec<Arc<[u8]>> = everything().iter().map(|shot| renderer.render_jpeg(&shot.input())).collect();
    pictures.push(renderer.render_jpeg(&Shot::new("", image(), &[]).showing(noise.clone()).input()));
    pictures.extend([100, 0].map(|quality| jpeg::encode(&noise, quality).into()));
    for jpeg in pictures {
        assert!(jpeg.starts_with(&[0xFF, 0xD8]) && jpeg.ends_with(&[0xFF, 0xD9]));
        assert!((100..=MAX_SCREEN_JPEG).contains(&jpeg.len()), "{}", jpeg.len());
        // What the reference is known to send: baseline, 8 bit, 480 x 480, three components with the colours at half size, in one scan.
        let mut segments = Vec::new();
        let mut rest = &jpeg[2..];
        while rest[1] != 0xDA {
            let length = usize::from(u16::from_be_bytes([rest[2], rest[3]]));
            segments.push((rest[1], rest[4..2 + length].to_vec()));
            rest = &rest[2 + length..];
        }
        let kinds: HashSet<u8> = segments.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(kinds, HashSet::from([0xE0, 0xDB, 0xC0, 0xC4]));
        let frame = &segments.iter().find(|(kind, _)| *kind == 0xC0).unwrap().1;
        assert_eq!(frame[..], [8, 1, 0xE0, 1, 0xE0, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        assert_eq!(rest[2..14], [0, 12, 3, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0], "one scan with all three components");
    }
}

fn decoded(jpeg: &[u8]) -> Vec<[u8; 3]> {
    JpegDecoder::new(ZCursor::new(jpeg)).decode().unwrap().as_chunks().0.to_vec()
}

#[test]
fn the_jpeg_looks_like_the_preview() {
    let mut renderer = Renderer::new();
    for shot in everything() {
        let (jpeg, picture) = (decoded(&renderer.render_jpeg(&shot.input())), preview(&mut renderer, &shot));
        let inside: Vec<_> = jpeg.iter().zip(&picture).filter(|(_, p)| p[3] == 255).collect();
        for color in 0..3 {
            let (mut shift, mut off) = (0, 0);
            for (a, b) in &inside {
                shift += i64::from(a[color]) - i64::from(b[color]);
                off += u64::from(a[color].abs_diff(b[color]));
            }
            let [shift, off] = [shift as f64, off as f64].map(|sum| sum / inside.len() as f64);
            // Hard edges between strong colours suffer most from colours at half size.
            let hard = shot.name.contains("busy") || shot.name == "image-pump";
            assert!(
                shift.abs() < 1.0 && off < if hard { 6.0 } else { 3.0 },
                "{}, colour {color}: {off:.2}, on average {shift:+.2}",
                shot.name
            );
        }
    }
}

#[test]
fn turns_clockwise_for_the_screen_but_not_for_the_preview() {
    let shot = at(face(ScreenFace::Dual), 1.0, &[(COOLANT, 31.0), (ids::CPU_TEMPERATURE, 77.0)]);
    let mut renderer = Renderer::new();
    let (straight, picture) = (decoded(&renderer.render_jpeg(&shot.input())), preview(&mut renderer, &shot));
    for rotation in [90, 180, 270] {
        let mut turned = shot.clone();
        turned.config.rotation = rotation;
        let result = decoded(&renderer.render_jpeg(&turned.input()));
        for i in (0..480 * 480).step_by(7) {
            let (x, y) = (i % 480, i / 480);
            let (tx, ty) = match rotation {
                90 => (479 - y, x),
                180 => (479 - x, 479 - y),
                _ => (y, 479 - x),
            };
            let (a, b) = (straight[i], result[ty * 480 + tx]);
            assert!((0..3).all(|c| a[c].abs_diff(b[c]) < 60), "{rotation}, {x},{y}: {a:?} and {b:?}");
        }
        assert!(preview(&mut renderer, &turned) == picture);
    }
    // An impossible value, which the rules should have removed, is shown upright.
    let mut odd = shot.clone();
    odd.config.rotation = 45;
    assert_eq!(renderer.render_jpeg(&shot.input()), renderer.render_jpeg(&odd.input()));
}

#[test]
fn a_missing_sensor_is_a_dash_and_an_empty_arc() {
    let mut renderer = Renderer::new();
    let bad: [&[(&str, f64)]; 4] = [&[], &[(COOLANT, f64::NAN)], &[(COOLANT, f64::INFINITY)], &[(ids::CPU_TEMPERATURE, 50.0)]];
    for values in bad {
        let dial = dial(&mut renderer, &at(face(ScreenFace::Gauge), 1.0, values));
        assert_eq!((dial.value, dial.fill, dial.label.as_str()), (None, 0, "Coolant"));
    }
    let picture = preview(&mut renderer, &at(face(ScreenFace::Gauge), 2.0, &[]));
    assert!(picture.iter().all(|[r, g, b, _]| r.max(g).max(b) - r.min(g).min(b) < 12));
    // When it comes back it is simply there: gliding up from anywhere would show readings that never were.
    assert_eq!(shown(&mut renderer, 3.0, 41.0), 41);
}

#[test]
fn readings_glide_to_the_new_value() {
    let r = &mut Renderer::new();
    assert_eq!(shown(r, 10.0, 30.0), 30); // the first reading at once
    assert_eq!(shown(r, 11.0, 50.0), 30);
    let seen: Vec<i32> = (1..=30).map(|i| shown(r, 11.0 + f64::from(i) * 0.03, 50.0)).collect();
    assert!(seen.is_sorted() && (33..=48).contains(&seen[4]), "{seen:?}");
    assert!(seen.iter().collect::<HashSet<_>>().len() > 6);
    assert_eq!(shown(r, 12.0, 50.0), 50);

    // A change on the way continues from what is on the screen.
    assert_eq!(shown(r, 20.0, 20.0), 50);
    let middle = shown(r, 20.1, 20.0);
    assert!((25..=45).contains(&middle), "{middle}");
    assert_eq!(shown(r, 20.1001, 60.0), middle);
    assert!((middle + 1..=60).contains(&shown(r, 20.2, 60.0)));
}

#[test]
fn readings_jump_when_there_is_nothing_to_glide_from() {
    let r = &mut Renderer::new();
    assert_eq!(shown(r, 5.0, 30.0), 30);
    // Another sensor.
    let load = ScreenConfig { primary_sensor_id: ids::CPU_LOAD.into(), ..face(ScreenFace::Gauge) };
    assert_eq!(dial(r, &at(load, 5.1, &[(ids::CPU_LOAD, 80.0)])).value.unwrap(), "80");
    // A caller that never moves its clock still sees every reading.
    for value in [31, 55, 42] {
        assert_eq!(shown(r, 5.1, f64::from(value)), value);
    }
    // A caller whose clock started again.
    assert_eq!(shown(r, 0.5, 33.0), 33);
    // Another unit is the same reading.
    assert_eq!(dial(r, &Shot { fahrenheit: true, ..gauge(0.6, 33.0) }).value.unwrap(), "91");
    // After a long pause it has long arrived.
    shown(r, 1.0, 60.0);
    assert_eq!(shown(r, 500.0, 60.0), 60);
}

#[test]
fn an_unchanged_picture_is_the_same_arc() {
    let mut r = Renderer::new();
    let first = r.render_jpeg(&gauge(1.0, 30.0).input());
    assert!(Arc::ptr_eq(&first, &r.render_jpeg(&gauge(2.0, 30.0).input())));
    assert!(Arc::ptr_eq(&first, &r.render_jpeg(&gauge(3.0, 30.01).input()))); // too little to see
    let clock = r.render_jpeg(&at(face(ScreenFace::Clock), 4.0, &[]).input());
    assert_ne!(first, clock);
    r.render_pixels(&at(face(ScreenFace::Clock), 6.0, &[]).input());
    assert!(Arc::ptr_eq(&clock, &r.render_jpeg(&at(face(ScreenFace::Clock), 7.0, &[]).input())));
    assert_eq!(first, r.render_jpeg(&gauge(8.0, 30.0).input()));
}

#[test]
fn next_change_lets_a_still_picture_rest() {
    let r = Renderer::new();
    let hour = Duration::from_secs(3600);
    assert_eq!(r.next_change(&at(image(), 0.0, &[]).showing(pictures::landscape()).input()), hour);
    assert_eq!(r.next_change(&at(image(), 0.0, &[]).input()), hour);

    let ms = Duration::from_millis;
    let mut clock = at(face(ScreenFace::Clock), 0.0, &[]);
    assert_eq!(r.next_change(&clock.input()), ms(1000));
    clock.clock.millisecond = 999;
    assert_eq!(r.next_change(&clock.input()), ms(1));
    clock.clock.millisecond = u16::MAX;
    assert_eq!(r.next_change(&clock.input()), ms(1));

    let mut film = at(image(), 0.0, &[]);
    film.media = Some(load(&files::plasma(3, 7)));
    assert_eq!(r.next_change(&film.input()), ms(70));
    film.time = ms(60);
    assert_eq!(r.next_change(&film.input()), ms(10));
}

#[test]
fn next_change_follows_the_readings() {
    let ms = Duration::from_millis;
    let mut r = Renderer::new();
    let next = |r: &Renderer, seconds: f64, value: f64, age: f64| {
        let mut shot = gauge(seconds, value);
        shot.sensors.at = Duration::from_secs_f64((seconds - age).max(0.0));
        r.next_change(&shot.input())
    };
    let render = |r: &mut Renderer, seconds: f64, value: f64| drop(r.render_jpeg(&gauge(seconds, value).input()));

    assert_eq!(next(&r, 101.0, 30.0, 0.3), ms(33)); // not drawn yet
    render(&mut r, 101.0, 30.0);
    assert_eq!(next(&r, 101.0, 30.0, 0.3), ms(720)); // just after the next reading
    assert_eq!(next(&r, 101.0, 30.0, 1.2), ms(100)); // which is late
    assert_eq!(next(&r, 101.0, 30.0, 60.0), ms(1000)); // or not coming
    assert_eq!(next(&r, 101.0, 30.0, -9.0), ms(1000)); // or from the future
    assert_eq!(next(&r, 102.0, 45.0, 0.3), ms(33));
    render(&mut r, 102.0, 45.0);
    assert_eq!(next(&r, 102.0, 45.0, 0.3), ms(100));
    assert_eq!(next(&r, 102.04, 45.0, 0.3), ms(60));
    assert_eq!(next(&r, 102.1, 45.0, 0.3), ms(100));
    render(&mut r, 102.7, 45.0);
    assert!(next(&r, 102.7, 45.0, 0.3) > ms(500));
    // A move of a tenth of a degree is one or two steps, not twenty frames.
    render(&mut r, 103.0, 45.1);
    assert!((ms(66)..=ms(720)).contains(&next(&r, 103.0, 45.1, 0.3)));

    // Before anything has been measured, with every time at its smallest.
    let config = face(ScreenFace::Gauge);
    let sensors = SensorSnapshot::default();
    let nothing = ScreenInput {
        config: &config,
        sensors: &sensors,
        sensor_info: &[],
        media: None,
        clock: WallClock::default(),
        time: Duration::ZERO,
        fahrenheit: false,
    };
    r.render_jpeg(&nothing);
    assert!((ms(100)..=ms(1020)).contains(&r.next_change(&nothing)));
    let clock = face(ScreenFace::Clock);
    r.render_jpeg(&ScreenInput { config: &clock, ..nothing });
}

#[test]
fn a_device_reading_takes_at_most_three_new_jpegs_even_with_extra_wakeups() {
    let (mut device, mut preview) = (Renderer::new(), Renderer::new());
    let shot = |seconds, cpu| at(face(ScreenFace::Dual), seconds, &[(COOLANT, 33.), (ids::CPU_TEMPERATURE, cpu)]);
    let first = shot(0., 50.);
    let mut last = device.render_jpeg(&first.input());
    preview.render_pixels(&first.input());
    let mut next = shot(1., 53.);
    preview.render_pixels(&next.input());
    assert_eq!(preview.next_change(&next.input()), Duration::from_millis(33));
    let mut changes = vec![];
    for ms in (0..=600).step_by(10) {
        next.time = Duration::from_millis(1000 + ms);
        let jpeg = device.render_jpeg(&next.input());
        if !Arc::ptr_eq(&last, &jpeg) {
            changes.push(ms);
            last = jpeg;
        }
    }
    assert_eq!(changes, [100, 200, 300]);
    assert_eq!(last, Renderer::new().render_jpeg(&next.input()));
}

#[test]
fn following_next_change_misses_nothing_visible() {
    let mut r = Renderer::new();
    let mut random = Random(3);
    let (mut now, mut value) = (10.0, 35.0);
    for reading in 0..12 {
        let range = if reading % 3 == 0 { 12.0 } else { 0.6 };
        value += (random.below(1000) as f64 / 1000.0 - 0.5) * range;
        let end = now + 1.0;
        while now < end {
            let shot = gauge(now, value);
            let scene = r.compose(&shot.input());
            let next = r.next_change(&shot.input()).as_secs_f64();
            assert!((0.001..=1.021).contains(&next), "{next}");
            let mut t = now;
            while t < (now + next - 0.034).min(end) {
                assert_eq!(scene, r.compose(&gauge(t, value).input()));
                t += 0.004;
            }
            now += next;
        }
    }
}

fn playing(file: &[u8]) -> impl Fn(f64, ScreenConfig, &[(&str, f64)]) -> Shot + use<> {
    let media = load(file);
    move |seconds, config, values| Shot { media: Some(media.clone()), ..at(config, seconds, values) }
}

#[test]
fn an_animation_is_drawn_once_and_then_repeated() {
    let play = playing(&files::plasma(4, 4));
    for rotation in [0, 90] {
        let mut r = Renderer::new();
        let config = ScreenConfig { rotation, ..image() };
        let mut frame = |n: usize, config: &ScreenConfig| r.render_jpeg(&play(n as f64 * 0.04 + 0.001, config.clone(), &[]).input());
        let first: Vec<Arc<[u8]>> = (0..4).map(|n| frame(n, &config)).collect();
        assert_eq!(first.iter().collect::<HashSet<_>>().len(), 4);
        for (n, picture) in first.iter().enumerate() {
            assert!(Arc::ptr_eq(picture, &frame(4 + n, &config)));
            assert!(Arc::ptr_eq(picture, &frame(8 + n, &config)));
        }
        // Not when anything else about the picture is different.
        assert_ne!(first[0], frame(12, &ScreenConfig { rotation: 180, ..image() }));
        assert_ne!(first[0], frame(12, &ScreenConfig { show_reading: true, ..config.clone() }));
        assert_eq!(first[0], frame(12, &config));
    }
}

#[test]
fn an_animation_with_a_reading_is_drawn_again_only_when_the_number_changes() {
    let play = playing(&files::plasma(3, 4));
    let mut r = Renderer::new();
    let config = ScreenConfig { show_reading: true, ..image() };
    let mut frame = |seconds: f64, value: f64| r.render_jpeg(&play(seconds, config.clone(), &[(COOLANT, value)]).input());
    let first = frame(0.001, 33.1);
    frame(0.041, 33.1);
    frame(0.081, 33.1);
    assert!(Arc::ptr_eq(&first, &frame(0.121, 33.1)));
    assert!(Arc::ptr_eq(&first, &frame(0.241, 33.3))); // still 33
    assert_eq!(first, frame(12.001, 41.0)); // the glide starts from what was there
    assert_ne!(first, frame(24.001, 41.0));
    frame(36.001, 33.1);
    assert!(Arc::ptr_eq(&first, &frame(48.001, 33.1)), "the earlier number is back");
    // At the same instant, a new reading is shown immediately.
    for value in 50..80 {
        frame(48.001, f64::from(value));
    }
    assert_eq!(Arc::strong_count(&first), 1, "old readings must be evicted");
}

#[test]
fn the_renderer_does_not_keep_media_alive() {
    let media: Arc<dyn ScreenMedia> = Arc::new(Media::still(pictures::landscape()));
    let mut shot = Shot { media: Some(media.clone()), ..at(image(), 0.0, &[]) };
    let mut r = Renderer::new();
    r.render_jpeg(&shot.input());
    r.render_pixels(&shot.input());
    shot.media = None;
    assert_eq!(Arc::strong_count(&media), 1);
}

struct Foreign;

impl ScreenMedia for Foreign {
    fn frame_count(&self) -> usize {
        1
    }
    fn duration(&self) -> Duration {
        Duration::ZERO
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[test]
fn media_that_cannot_be_drawn_show_the_background() {
    let mut r = Renderer::new();
    let green = Rgb::new(10, 60, 20);
    let mut shot = at(ScreenConfig { background: green, ..image() }, 0.0, &[]);
    for media in [None, Some(Arc::new(Foreign) as Arc<dyn ScreenMedia>)] {
        shot.media = media;
        assert_eq!(preview(&mut r, &shot)[240 * 480 + 240], [10, 60, 20, 255]);
        assert_eq!(r.next_change(&shot.input()), Duration::from_secs(3600));
    }
}

/// Somebody asks for a picture before there is one. A dark screen would look broken.
#[test]
fn it_says_that_no_picture_was_chosen_yet() {
    let written = |config: ScreenConfig| {
        let picture = preview(&mut Renderer::new(), &at(config, 0.0, &[]));
        picture.iter().filter(|[r, g, b, _]| r.max(g).max(b) > &60).count()
    };
    assert!(written(image()) > 2000);
    // This one is only being loaded, or it is gone and the app says why.
    assert_eq!(written(ScreenConfig { media_id: Some("0".repeat(32)), ..image() }), 0);
}

#[test]
fn see_through_pictures_show_the_background() {
    let shot = at(ScreenConfig { background: Rgb::new(0, 0, 200), ..image() }, 0.0, &[]).showing(pictures::sticker());
    let picture = preview(&mut Renderer::new(), &shot);
    assert_eq!((picture[20 * 480 + 240], picture[240 * 480 + 240]), ([0, 0, 200, 255], [255, 216, 61, 255]));
    // Also as frames of an animation, which are stored in another way.
    let sticker = files::png(&straight(&pictures::sticker()), 480);
    let still = load(&sticker);
    assert_eq!(still.frame_count(), 1);
    let webp = files::webp(&straight(&pictures::sticker()), 480);
    let media = load(&files::animated_webp(480, 480, &[(webp.clone(), 50), (webp, 50)]));
    let film = preview(&mut Renderer::new(), &Shot { media: Some(media), ..shot });
    assert_eq!((film[20 * 480 + 240], film[240 * 480 + 240]), ([0, 0, 200, 255], [255, 216, 61, 255]));
}

fn straight(pixels: &[Pixel]) -> Vec<u8> {
    let part = |v: u8, a: u8| if a == 0 { 0 } else { (u32::from(v) * 255 / u32::from(a)).min(255) as u8 };
    pixels.iter().flat_map(|&[r, g, b, a]| [part(r, a), part(g, a), part(b, a), a]).collect()
}

#[test]
fn clock_texts() {
    let read = |whole_day: bool, clock: WallClock| {
        let config = ScreenConfig { clock_24_hour: whole_day, ..face(ScreenFace::Clock) };
        match Renderer::new().compose(&Shot { clock, ..at(config, 0.0, &[]) }.input()).face {
            Face::Clock(Clock { time, half_day, date, second }) => (time, half_day, date, second),
            other => panic!("{other:?}"),
        }
    };
    let text = |time: &str, half: &'static str, date: &str, second: u8| (time.to_string(), half, date.to_string(), second);
    let evening = WallClock { hour: 21, minute: 5, second: 7, ..CLOCK };
    assert_eq!(read(true, evening), text("21:05", "", "Wed 30 Dec", 7));
    assert_eq!(read(false, evening), text("9:05", "PM", "Wed 30 Dec", 7));
    let new_year = WallClock { year: 2027, month: 1, day: 1, weekday: 5, hour: 0, minute: 0, second: 0, millisecond: 0 };
    assert_eq!(read(false, new_year), text("12:00", "AM", "Fri 1 Jan", 0));
    assert_eq!(read(false, WallClock { hour: 12, minute: 30, ..new_year }).0, "12:30");
    // A leap second, and nonsense.
    assert_eq!(read(true, WallClock { second: 60, ..new_year }).3, 59);
    read(false, WallClock { month: 255, day: 255, weekday: 255, hour: 255, minute: 255, second: 255, ..new_year });
}

#[test]
fn the_same_calls_give_the_same_pictures() {
    let run = || {
        let mut r = Renderer::new();
        let shot = |i: u32| {
            at(face(ScreenFace::Dual), f64::from(i) * 0.2, &[(COOLANT, 30.0 + f64::from(i / 3 * 9)), (ids::CPU_TEMPERATURE, 60.0)])
        };
        (0..6).map(|i| r.render_jpeg(&shot(i).input())).collect::<Vec<_>>()
    };
    assert_eq!(run(), run());
}

#[test]
fn labels_shrink_and_are_then_cut() {
    let id = "x.temperature";
    let named = |name: &str| {
        let config = ScreenConfig { primary_sensor_id: id.into(), ..face(ScreenFace::Gauge) };
        Shot { info: vec![SensorInfo::new(id, name, SensorKind::Temperature)], ..at(config, 0.0, &[(id, 50.0)]) }
    };
    let picture = preview(&mut Renderer::new(), &named("Motherboard voltage regulator number two"));
    let lit = |x: &usize| (396..422).any(|y| picture[y * 480 + x][..3].iter().all(|v| *v > 90));
    let lit: Vec<usize> = (0..480).filter(lit).collect();
    assert!((118..=140).contains(&lit[0]) && (340..=362).contains(&lit[lit.len() - 1]), "{} to {}", lit[0], lit[lit.len() - 1]);
    // Names that cannot be drawn must not stop the screen.
    for name in ["", " ", "温度", "a\u{301}🔥", "ß…", &"W".repeat(4000), &" ".repeat(4000)] {
        preview(&mut Renderer::new(), &named(name));
    }
}

#[test]
fn nonsense_from_a_driver_stays_short() {
    let mut r = Renderer::new();
    for value in [1e300, -1e300, f64::MAX, f64::MIN_POSITIVE, -0.0] {
        for id in [COOLANT, ids::PUMP_RPM, ids::CPU_LOAD, "cpu.clock"] {
            let config = ScreenConfig { primary_sensor_id: id.into(), ..face(ScreenFace::Gauge) };
            let shot = at(config, 0.0, &[(id, value)]);
            assert!(dial(&mut r, &shot).value.unwrap().chars().count() <= 7);
            r.render_pixels(&shot.input());
        }
    }
}
