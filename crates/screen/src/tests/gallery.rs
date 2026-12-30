// SPDX-License-Identifier: GPL-3.0-or-later
//! Every face in every state worth looking at. Written to `artifacts/screen-rust` for people, and used by the tests that check them all.
use std::{fs, path::PathBuf, sync::Arc, time::Duration};

use nocue_core::{
    color::Rgb,
    config::{ScreenConfig, ScreenFace},
    limit::Stop,
    screen::{Design, Element, ElementKind, Framing, MediaLoader, ScreenInput, ScreenMedia, ScreenRenderer, Typeface, WallClock},
    sensor::{SensorInfo, SensorKind, SensorSnapshot, ids},
};

use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

use super::{files, pictures};
use crate::{
    Loader, Renderer,
    canvas::Pixel,
    media::{Media, over},
    renderer::cut_round,
};

/// An input that owns everything it consists of.
#[derive(Clone)]
pub struct Shot {
    pub name: String,
    pub config: ScreenConfig,
    pub sensors: SensorSnapshot,
    pub info: Vec<SensorInfo>,
    pub media: Option<Arc<dyn ScreenMedia>>,
    pub clock: WallClock,
    pub time: Duration,
    pub fahrenheit: bool,
}

pub const CLOCK: WallClock = WallClock { year: 2026, month: 12, day: 30, weekday: 3, hour: 21, minute: 47, second: 23, millisecond: 0 };

pub fn known() -> Vec<SensorInfo> {
    use SensorKind::*;
    [
        (ids::COOLANT, "Coolant", Temperature),
        (ids::COOLER_PROBE, "External probe", Temperature),
        (ids::CPU_TEMPERATURE, "CPU package", Temperature),
        (ids::GPU_TEMPERATURE, "GPU temperature", Temperature),
        (ids::CPU_LOAD, "CPU load", Load),
        (ids::GPU_LOAD, "GPU load", Load),
        (ids::GPU_POWER, "GPU power", Power),
        (ids::MEMORY_LOAD, "Memory load", Load),
        (ids::PUMP_RPM, "Pump", Speed),
        ("cooler.fan3.rpm", "Fan 3", Speed),
        ("cpu.clock", "CPU clock", Clock),
        ("gpu.hotspot", "GPU hot spot temperature", Temperature),
    ]
    .map(|(id, name, kind)| SensorInfo::new(id, name, kind))
    .into()
}

impl Shot {
    pub fn new(name: &str, config: ScreenConfig, values: &[(&str, f64)]) -> Self {
        let values = values.iter().map(|(id, value)| (id.to_string(), *value)).collect();
        Self {
            name: name.into(),
            config,
            sensors: SensorSnapshot { at: Duration::from_millis(700), values },
            info: known(),
            media: None,
            clock: CLOCK,
            time: Duration::from_secs(1),
            fahrenheit: false,
        }
    }

    pub fn input(&self) -> ScreenInput<'_> {
        ScreenInput {
            config: &self.config,
            sensors: &self.sensors,
            sensor_info: &self.info,
            media: self.media.as_ref(),
            clock: self.clock,
            time: self.time,
            fahrenheit: self.fahrenheit,
        }
    }

    pub fn showing(mut self, pixels: Vec<Pixel>) -> Self {
        self.media = Some(Arc::new(Media::still(pixels)));
        self
    }

    fn fahrenheit(mut self) -> Self {
        self.fahrenheit = true;
        self
    }

    fn at(mut self, month: u8, day: u8, weekday: u8, [hour, minute, second]: [u8; 3]) -> Self {
        self.clock = WallClock { month, day, weekday, hour, minute, second, ..CLOCK };
        self
    }
}

pub fn face(face: ScreenFace) -> ScreenConfig {
    ScreenConfig { face, ..ScreenConfig::default() }
}

const GREY: Rgb = Rgb::new(0x80, 0x80, 0x80);
const PAPER: Rgb = Rgb::new(0xF2, 0xEF, 0xE8);
const INK: Rgb = Rgb::new(0x20, 0x22, 0x28);
const NAVY: Rgb = Rgb::new(0x0B, 0x16, 0x2E);
const RED: Rgb = Rgb::new(0xE0, 0x10, 0x10);
const GREEN: Rgb = Rgb::new(0x3D, 0xE0, 0x7C);
const ORANGE: Rgb = Rgb::new(0xFF, 0x8A, 0x1F);
const VIOLET: Rgb = Rgb::new(0xB4, 0x7C, 0xFF);

fn colors(config: &ScreenConfig, accent: Rgb, text: Rgb, background: Rgb) -> ScreenConfig {
    ScreenConfig { accent, text, background, ..config.clone() }
}

pub fn gauges() -> Vec<Shot> {
    let g = face(ScreenFace::Gauge);
    let of = |name: &str, id: &str, value: f64| Shot::new(name, ScreenConfig { primary_sensor_id: id.into(), ..g.clone() }, &[(id, value)]);
    let in_colors = |name: &str, accent: Rgb, text: Rgb, back: Rgb, value: f64| {
        Shot::new(name, colors(&g, accent, text, back), &[(ids::COOLANT, value)])
    };
    let mut cut = of("gauge-cut-name", "vrm", 48.0);
    cut.info = vec![SensorInfo::new("vrm", "Motherboard voltage regulator", SensorKind::Temperature)];
    vec![
        of("gauge-normal", ids::COOLANT, 31.6),
        of("gauge-warm", ids::COOLANT, 46.0),
        of("gauge-hot", ids::COOLANT, 54.0),
        Shot::new("gauge-missing", g.clone(), &[]),
        of("gauge-cpu", ids::CPU_TEMPERATURE, 63.0),
        of("gauge-cpu-hot-fahrenheit", ids::CPU_TEMPERATURE, 97.0).fahrenheit(),
        of("gauge-load-100", ids::GPU_LOAD, 100.0),
        of("gauge-load-7", ids::CPU_LOAD, 7.0),
        of("gauge-pump", ids::PUMP_RPM, 2254.0),
        of("gauge-power", ids::GPU_POWER, 386.0),
        of("gauge-clock-speed", "cpu.clock", 5512.0),
        of("gauge-long-name", "gpu.hotspot", 71.0),
        in_colors("gauge-bad-all-black", Rgb::BLACK, Rgb::BLACK, Rgb::BLACK, 31.6),
        in_colors("gauge-bad-grey", GREY, GREY, GREY, 31.6),
        in_colors("gauge-bad-red", RED, GREEN, RED, 54.0),
        in_colors("gauge-light", ORANGE, INK, PAPER, 34.0),
        in_colors("gauge-navy-green", GREEN, Rgb::WHITE, NAVY, 34.0),
        in_colors("gauge-violet", VIOLET, Rgb::WHITE, Rgb::BLACK, 41.0),
        of("gauge-lowest", ids::COOLANT, 12.0),
        of("gauge-below-zero", ids::COOLER_PROBE, -14.2),
        cut,
        in_colors("gauge-white", Rgb::WHITE, Rgb::WHITE, Rgb::BLACK, 38.0),
    ]
}

pub fn heating() -> Vec<Shot> {
    let one = |t: u8| Shot::new(&format!("heating-{t}"), face(ScreenFace::Gauge), &[(ids::COOLANT, f64::from(t))]);
    [30, 38, 42, 44, 46, 48, 50, 53].map(one).into()
}

pub fn duals() -> Vec<Shot> {
    let d = face(ScreenFace::Dual);
    let of = |name: &str, (a, x): (&str, f64), (b, y): (&str, f64)| {
        Shot::new(name, ScreenConfig { primary_sensor_id: a.into(), secondary_sensor_id: b.into(), ..d.clone() }, &[(a, x), (b, y)])
    };
    let warm = |name: &str, coolant: f64, cpu: f64| of(name, (ids::COOLANT, coolant), (ids::CPU_TEMPERATURE, cpu));
    let in_colors = |name: &str, accent: Rgb, text: Rgb, back: Rgb| {
        Shot::new(name, colors(&d, accent, text, back), &[(ids::COOLANT, 31.6), (ids::CPU_TEMPERATURE, 52.0)])
    };
    vec![
        warm("dual-normal", 31.6, 52.0),
        warm("dual-hot", 49.0, 96.0),
        Shot::new("dual-one-missing", d.clone(), &[(ids::COOLANT, 33.0)]),
        warm("dual-fahrenheit", 38.0, 94.0).fahrenheit(),
        of("dual-loads-100", (ids::CPU_LOAD, 100.0), (ids::GPU_LOAD, 100.0)),
        of("dual-pump-power", (ids::PUMP_RPM, 2254.0), (ids::GPU_POWER, 386.0)),
        of("dual-cpu-gpu", (ids::CPU_TEMPERATURE, 61.0), (ids::GPU_TEMPERATURE, 74.0)),
        in_colors("dual-green", GREEN, Rgb::WHITE, Rgb::BLACK),
        in_colors("dual-white", Rgb::WHITE, Rgb::WHITE, Rgb::BLACK),
        in_colors("dual-orange-light", ORANGE, INK, PAPER),
        in_colors("dual-bad-grey", GREY, GREY, GREY),
        in_colors("dual-red", RED, Rgb::WHITE, Rgb::BLACK),
    ]
}

pub fn clocks() -> Vec<Shot> {
    let c = face(ScreenFace::Clock);
    let half = ScreenConfig { clock_24_hour: false, ..c.clone() };
    let shot = |name: &str, config: &ScreenConfig| Shot::new(name, config.clone(), &[]);
    vec![
        shot("clock-24", &c),
        shot("clock-12", &half),
        shot("clock-12-wide", &half).at(9, 23, 3, [10, 8, 59]),
        shot("clock-start", &c).at(5, 1, 5, [0, 0, 0]),
        shot("clock-ones", &colors(&c, ORANGE, Rgb::WHITE, Rgb::BLACK)).at(11, 11, 3, [11, 11, 41]),
        shot("clock-light", &colors(&c, RED, INK, PAPER)),
        shot("clock-bad", &colors(&c, NAVY, NAVY, NAVY)),
    ]
}

pub fn images() -> Vec<Shot> {
    let i = ScreenConfig { show_reading: true, ..face(ScreenFace::Image) };
    let plain = face(ScreenFace::Image);
    let of = |id: &str| ScreenConfig { primary_sensor_id: id.into(), ..i.clone() };
    let coolant = &[(ids::COOLANT, 31.6)];
    vec![
        Shot::new("image-plain", plain.clone(), &[]).showing(pictures::landscape()),
        Shot::new("image-reading", i.clone(), coolant).showing(pictures::landscape()),
        Shot::new("image-on-white", i.clone(), coolant).showing(pictures::white()),
        Shot::new("image-on-busy", i.clone(), &[(ids::COOLANT, 54.0)]).showing(pictures::busy()),
        Shot::new("image-on-black", of(ids::CPU_TEMPERATURE), &[(ids::CPU_TEMPERATURE, 96.0)]).showing(pictures::solid(Rgb::BLACK)),
        Shot::new("image-missing", i.clone(), &[]).showing(pictures::landscape()),
        Shot::new("image-dark-text", ScreenConfig { text: Rgb::BLACK, ..i.clone() }, coolant).showing(pictures::white()),
        Shot::new("image-pump", of(ids::PUMP_RPM), &[(ids::PUMP_RPM, 2254.0)]).showing(pictures::busy()),
        Shot::new("image-see-through", ScreenConfig { background: NAVY, ..plain.clone() }, &[]).showing(pictures::sticker()),
        Shot::new("image-nothing", plain, &[]),
        Shot::new("image-none", i, coolant),
    ]
}

pub fn rotations() -> Vec<Shot> {
    let one = |rotation: u16| {
        let config = ScreenConfig { rotation, ..face(ScreenFace::Gauge) };
        Shot::new(&format!("rotated-{rotation}"), config, &[(ids::COOLANT, 31.6)])
    };
    [0, 90, 180, 270].map(one).into()
}

pub fn folder() -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/screen-rust");
    fs::create_dir_all(&folder).unwrap();
    folder
}

pub fn preview(renderer: &mut Renderer, shot: &Shot) -> Vec<Pixel> {
    renderer.render_pixels(&shot.input()).as_chunks::<4>().0.to_vec()
}

/// What the screen gets, cut to the circle.
fn on_the_screen(shot: &Shot) -> Vec<Pixel> {
    let jpeg = Renderer::new().render_jpeg(&shot.input());
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let picture = JpegDecoder::new_with_options(ZCursor::new(jpeg), options).decode().unwrap();
    let mut round = vec![[0; 4]; 480 * 480];
    cut_round(picture.as_chunks().0, &mut round);
    round
}

/// Every picture by itself, and all of them at half the size on one sheet.
fn write(sheet: &str, pictures: &[(String, Vec<Pixel>)]) {
    const COLUMNS: usize = 4;
    const CELL: usize = 250;
    let rows = pictures.len().div_ceil(COLUMNS);
    let mut all = vec![[0x38, 0x3A, 0x40, 255]; COLUMNS * CELL * rows * CELL];
    for (i, (name, picture)) in pictures.iter().enumerate() {
        fs::write(folder().join(format!("{name}.png")), pictures::png(picture, 480)).unwrap();
        let corner = (i / COLUMNS * CELL + 5) * COLUMNS * CELL + i % COLUMNS * CELL + 5;
        for at in 0..240 * 240 {
            let (x, y) = (at % 240, at / 240);
            let four = [0, 1, 480, 481].map(|next| picture[y * 2 * 480 + x * 2 + next]);
            let half: Pixel = std::array::from_fn(|c| (four.iter().map(|p| u32::from(p[c])).sum::<u32>() / 4) as u8);
            let below = &mut all[corner + y * COLUMNS * CELL + x];
            *below = over(half, *below);
        }
    }
    fs::write(folder().join(format!("_{sheet}.png")), pictures::png(&all, COLUMNS * CELL)).unwrap();
}

fn write_previews(sheet: &str, shots: &[Shot]) {
    let picture = |shot: &Shot| (shot.name.clone(), preview(&mut Renderer::new(), shot));
    write(sheet, &shots.iter().map(picture).collect::<Vec<_>>());
}

#[test]
fn gauge() {
    write_previews("gauge", &gauges());
}

#[test]
fn heat() {
    write_previews("heating", &heating());
}

#[test]
fn dual() {
    write_previews("dual", &duals());
}

#[test]
fn clock() {
    write_previews("clock", &clocks());
}

#[test]
fn image() {
    write_previews("image", &images());
}

#[test]
fn rotated() {
    write("rotated", &rotations().iter().map(|shot| (shot.name.clone(), on_the_screen(shot))).collect::<Vec<_>>());
}

/// How a reading glides from 31 to 52 degrees: one renderer, a tenth of a second apart.
#[test]
fn glide() {
    let mut renderer = Renderer::new();
    let at = |milliseconds: u64, value: f64| Shot {
        time: Duration::from_millis(milliseconds),
        ..Shot::new("", face(ScreenFace::Gauge), &[(ids::COOLANT, value)])
    };
    preview(&mut renderer, &at(0, 31.0));
    let pictures: Vec<_> = (0..8).map(|i| (format!("glide-{i}"), preview(&mut renderer, &at(1000 + i * 100, 52.0)))).collect();
    write("glide", &pictures);
}

/// One after the other, as many seconds as a graph goes back.
pub fn after_a_minute(shot: &Shot, readings: impl Fn(f64) -> Vec<(&'static str, f64)>) -> Vec<Pixel> {
    let mut renderer = Renderer::new();
    let mut shot = shot.clone();
    for second in 0..=90 {
        shot.time = Duration::from_millis(second * 1000 + 300);
        shot.sensors.at = Duration::from_secs(second);
        shot.sensors.values = readings(second as f64).into_iter().map(|(id, value)| (id.to_string(), value)).collect();
        renderer.compose(&shot.input());
    }
    // When all glides are over.
    shot.time += Duration::from_millis(650);
    preview(&mut renderer, &shot)
}

pub fn evening(at: f64) -> Vec<(&'static str, f64)> {
    let wave = (at / 7.0).sin() + 0.5 * (at / 2.3).sin();
    vec![
        (ids::COOLANT, 33.4 + 0.4 * wave),
        (ids::CPU_TEMPERATURE, 61.0 + 9.0 * wave),
        (ids::GPU_TEMPERATURE, 57.0 + 2.0 * wave),
        (ids::CPU_LOAD, 38.0 + 14.0 * wave),
        (ids::GPU_LOAD, 71.0 + 6.0 * wave),
        (ids::MEMORY_LOAD, 47.0),
        (ids::PUMP_RPM, 2254.0),
    ]
}

fn heavy_load(at: f64) -> Vec<(&'static str, f64)> {
    let wave = (at / 9.0).sin();
    vec![
        (ids::COOLANT, 48.0 + wave),
        (ids::CPU_TEMPERATURE, 94.0 + 4.0 * wave),
        (ids::GPU_TEMPERATURE, 86.0),
        (ids::CPU_LOAD, 100.0),
        (ids::GPU_LOAD, 99.0),
        (ids::MEMORY_LOAD, 88.0),
    ]
}

pub fn showing_design(design: Design) -> Shot {
    let name = design.name.to_lowercase().replace(' ', "-");
    Shot::new(&format!("design-{name}"), ScreenConfig { design, ..face(ScreenFace::Design) }, &[])
}

#[test]
fn designs() {
    for (sheet, readings) in
        [("", evening as fn(f64) -> Vec<(&'static str, f64)>), ("-hot", heavy_load), ("-missing", |_| vec![(ids::CPU_TEMPERATURE, 55.0)])]
    {
        let picture = |design: Design| {
            let shot = showing_design(design);
            (format!("{}{sheet}", shot.name), after_a_minute(&shot, readings))
        };
        write(&format!("designs{sheet}"), &crate::designs().into_iter().map(picture).collect::<Vec<_>>());
    }
}

/// Several readings on a picture, with names, sizes and places of their own.
pub fn overlays() -> Vec<Shot> {
    let of = |sensor: &str, name: &str, [x, y]: [i32; 2], height: u32| Element {
        sensor_id: sensor.into(),
        text: Some(name.into()),
        x,
        y,
        height,
        ..Element::default()
    };
    let three = vec![
        of(ids::COOLANT, "Water", [0, -128], 74),
        of(ids::CPU_TEMPERATURE, "Ryzen", [-92, 128], 46),
        of(ids::GPU_TEMPERATURE, "Radeon", [92, 128], 46),
    ];
    let arc = Element {
        kind: ElementKind::Arc,
        sensor_id: ids::GPU_LOAD.into(),
        width: 470,
        thickness: 10,
        from: 225,
        sweep: 270,
        colors: vec![Rgb::new(0xFF, 0xD2, 0x3E), Rgb::new(0xFF, 0x3B, 0x2E)],
        glow: 60,
        ..Element::default()
    };
    let corner = vec![
        arc,
        Element { typeface: Typeface::Light, ..of(ids::CPU_TEMPERATURE, "", [0, 150], 78) },
        Element { kind: ElementKind::Clock, y: -186, height: 24, ..Element::default() },
    ];
    let red = Element { colors: vec![Rgb::new(0xE0, 0x10, 0x30)], ..of(ids::COOLANT, "", [0, 0], 120) };
    let shot = |name: &str, overlay: &[Element]| {
        Shot::new(name, ScreenConfig { overlay: overlay.to_vec(), ..face(ScreenFace::Image) }, &evening(0.0))
    };
    let dark = |shot: Shot| Shot { config: ScreenConfig { text: Rgb::BLACK, ..shot.config }, ..shot };
    vec![
        shot("overlay-three", &three).showing(pictures::landscape()),
        shot("overlay-on-white", &three).showing(pictures::white()),
        shot("overlay-on-busy", &three).showing(pictures::busy()),
        dark(shot("overlay-dark-text", &three)).showing(pictures::white()),
        shot("overlay-arc", &corner).showing(pictures::landscape()),
        shot("overlay-arc-on-white", &corner).showing(pictures::white()),
        shot("overlay-red", &[red]).showing(pictures::sticker()),
        shot("overlay-nothing-behind", &three),
    ]
}

/// The same picture, moved, zoomed and turned: a field of 24 squares and a circle that has to stay round.
pub fn framed() -> Vec<Shot> {
    let picture = files::painted(900, 600, |x, y| {
        let (dx, dy) = (x as f32 - 450.0, y as f32 - 300.0);
        let is_ring = (dx.hypot(dy) - 220.0).abs() < 12.0;
        let shade = (x / 150 + y / 150) % 2 * 60;
        if is_ring { [255, 255, 255, 255] } else { [40 + (x / 5) as u8, 60 + shade as u8, 200 - (y / 5) as u8, 255] }
    });
    let file = files::png(&picture, 900);
    let all = [
        ("usual", Framing::default()),
        ("whole", Framing { zoom: 60, ..Framing::default() }),
        ("small-and-turned", Framing { zoom: 45, x: -60, y: 40, turn: 20 }),
        ("turned-45", Framing { turn: 45, ..Framing::default() }),
        ("close", Framing { zoom: 300, x: 500, y: 300, turn: 0 }),
        ("close-and-turned", Framing { zoom: 220, x: 200, y: 100, turn: 77 }),
        ("upside-down", Framing { zoom: 80, turn: 180, ..Framing::default() }),
        ("aside", Framing { zoom: 100, x: 200, y: -60, turn: 90 }),
    ];
    let shot = |(name, framing): (&str, Framing)| {
        let config = ScreenConfig { background: NAVY, framing, ..face(ScreenFace::Image) };
        let media = Loader.load_framed(&file, framing, &Stop::new()).unwrap();
        Shot { media: Some(media), ..Shot::new(&format!("framed-{name}"), config, &[]) }
    };
    all.map(shot).into()
}

#[test]
fn overlay() {
    write_previews("overlay", &overlays());
}

#[test]
fn framing() {
    write_previews("framed", &framed());
}
