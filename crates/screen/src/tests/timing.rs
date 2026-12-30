// SPDX-License-Identifier: GPL-3.0-or-later
//! What a picture costs. The numbers mean something in a release build: `cargo test --release -p nocue-screen timing`.
use std::{
    fmt::Write,
    fs,
    hint::black_box,
    time::{Duration, Instant},
};

use nocue_core::{
    config::{ScreenConfig, ScreenFace},
    limit::Stop,
    screen::{MediaLoader, ScreenRenderer, Typeface, WallClock},
    sensor::{SensorSnapshot, ids},
};

use super::{
    files,
    gallery::{self, Shot},
    pictures,
};
use crate::{Loader, Renderer};

fn sorted(mut times: Vec<f64>) -> Vec<f64> {
    times.sort_by(f64::total_cmp);
    times
}

/// The numbers of a debug build must not replace the real ones.
fn write_down(name: &str, text: &str) {
    let build = if cfg!(debug_assertions) { "-debug" } else { "" };
    fs::write(gallery::folder().join(format!("{name}{build}.txt")), text).unwrap();
}

fn milliseconds(action: impl FnOnce()) -> f64 {
    let start = Instant::now();
    action();
    start.elapsed().as_secs_f64() * 1000.0
}

#[test]
fn drawing_and_encoding_stay_cheap() {
    let base = |face: ScreenFace, rotation: u16| {
        let config = ScreenConfig { rotation, show_reading: true, ..gallery::face(face) };
        Shot::new("", config, &[(ids::COOLANT, 30.0), (ids::CPU_TEMPERATURE, 50.0)])
    };
    let warmer = |shot: &Shot, n: u64| {
        let mut shot = shot.clone();
        shot.time = Duration::from_secs(n);
        for value in shot.sensors.values.values_mut() {
            *value += (n % 20) as f64;
        }
        shot
    };
    let later = |shot: &Shot, n: u64| Shot { clock: WallClock { second: (n % 60) as u8, ..shot.clock }, ..shot.clone() };
    // The first round of an animation, before its pictures are ready.
    let film = Loader.load(&files::plasma(if cfg!(debug_assertions) { 5 } else { 42 }, 4), &Stop::new()).unwrap();
    let moving = |rotation: u16, show_reading: bool| {
        let mut shot = Shot { media: Some(film.clone()), ..base(ScreenFace::Image, rotation) };
        shot.config.show_reading = show_reading;
        shot
    };
    let next = |shot: &Shot, n: u64| Shot { time: Duration::from_millis(n * 40 + 1), ..shot.clone() };
    type Next<'a> = &'a dyn Fn(&Shot, u64) -> Shot;
    // Everything changes in every frame, which is far more than readings do.
    let busier = |shot: &Shot, n: u64| {
        let values = gallery::evening(n as f64).into_iter().map(|(id, value)| (id.to_string(), value)).collect();
        let sensors = SensorSnapshot { at: Duration::from_secs(n), values };
        Shot { time: Duration::from_secs(n) + Duration::from_millis(n * 33), sensors, ..shot.clone() }
    };
    let turning = |shot: &Shot, n: u64| Shot { time: Duration::from_millis(5000 + n * 34), ..shot.clone() };
    let usual: [(&str, Shot, Next<'_>); 8] = [
        ("gauge", base(ScreenFace::Gauge, 0), &warmer),
        ("gauge, turned 90", base(ScreenFace::Gauge, 90), &warmer),
        ("dual", base(ScreenFace::Dual, 0), &warmer),
        ("clock", base(ScreenFace::Clock, 0), &later),
        ("picture and reading", base(ScreenFace::Image, 0).showing(pictures::landscape()), &warmer),
        ("animation", moving(0, false), &next),
        ("animation, turned 90", moving(90, false), &next),
        ("animation and reading", moving(0, true), &next),
    ];
    let mut cases: Vec<(String, Shot, Next<'_>)> = usual.into_iter().map(|(name, shot, next)| (name.to_string(), shot, next)).collect();
    for design in crate::designs() {
        let moves = design.elements.iter().any(|element| element.motion > 0);
        let shot = gallery::showing_design(design);
        if moves {
            // Only the movement, as it is in between two readings.
            cases.push((format!("{} moving", shot.name), busier(&shot, 5), &turning));
        }
        cases.push((shot.name.clone(), shot, &busier));
    }
    let build = if cfg!(debug_assertions) { "Debug" } else { "Release" };
    let mut text = format!("{build} build, milliseconds per frame\n\n");
    for (name, shot, next) in cases {
        // A glide starts from the old value, so the second picture is still the first one. Those two do not count.
        let shots: Vec<Shot> = (0..42).map(|n| next(&shot, n)).collect();
        let times = |draw: &mut dyn FnMut(&Shot)| sorted(shots.iter().map(|shot| milliseconds(|| draw(shot))).skip(2).collect());
        let (mut one, mut other, mut bytes) = (Renderer::new(), Renderer::new(), 0);
        let preview = times(&mut |shot| _ = black_box(one.render_pixels(&shot.input()).len()));
        let all = times(&mut |shot| bytes += other.render_jpeg(&shot.input()).len());
        let last = shots[41].input();
        let same = milliseconds(|| (0..100).for_each(|_| drop(black_box(other.render_jpeg(&last))))) / 100.0;
        writeln!(
            text,
            "{name:<27} draw+jpeg best {:5.1}  median {:5.1}  worst {:5.1}   preview {:5.1}   unchanged {same:6.3}   {:5.1} KB",
            all[0],
            all[20],
            all[39],
            preview[20],
            bytes as f64 / 42.0 / 1024.0
        )
        .unwrap();
        // Generous, because a build may be running next to us.
        assert!(cfg!(debug_assertions) || all[20] < 40.0, "{name} takes {:.1} ms", all[20]);
    }
    write_down("timings", &text);
}

/// Where the time goes.
#[test]
fn stages() {
    use crate::{arc::Arc, canvas::Canvas, jpeg, letters::Letters, palette::Palette, soften};
    use nocue_core::color::Rgb;
    let (letters, palette) = (Letters::load(Typeface::Plain), Palette::new(&ScreenConfig::default()));
    let mut canvas = Canvas::new();
    let arc = Arc { middle: [240.0; 2], radius: 208.0, width: 28.0, from: 135.0, sweep: 270.0 };
    let mut text = String::new();
    let mut run = |name: &str, action: &mut dyn FnMut(&mut Canvas)| {
        let times = sorted((0..40).map(|_| milliseconds(|| action(&mut canvas))).collect());
        writeln!(text, "{name:<16} best {:5.2}  median {:5.2} ms", times[0], times[20]).unwrap();
    };
    run("round shade", &mut |c| c.shade_round(palette.track, palette.back));
    run("down shade", &mut |c| c.shade_down(palette.track, palette.back, palette.accent));
    run("track", &mut |c| arc.track(c, palette.track));
    run("arc 30%", &mut |c| arc.fill(c, &palette, 0.3, palette.accent));
    run("arc 100%", &mut |c| arc.fill(c, &palette, 1.0, palette.accent));
    run("number", &mut |c| letters.figures(c, "32", [240.0, 236.0], 200.0, Rgb::WHITE));
    run("label", &mut |c| letters.words(c, "Coolant", [240.0, 420.0], 36.0, 236.0, palette.muted));
    run("soften", &mut |c| soften::soften(c, Rgb::BLACK));
    let mut renderer = Renderer::new();
    renderer.render_pixels(&gallery::gauges()[0].input());
    let pixels = gallery::preview(&mut renderer, &gallery::gauges()[0]);
    run("jpeg", &mut |_| drop(black_box(jpeg::encode(&pixels, 85))));
    run("palette", &mut |_| _ = black_box(Palette::new(&ScreenConfig::default())));
    write_down("stages", &text);
}
