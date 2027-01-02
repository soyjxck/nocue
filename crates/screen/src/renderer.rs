// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Duration,
};

use nocue_core::{
    config::{MAX_SLIDES, ScreenConfig, ScreenFace},
    screen::{
        Background, Design, Element, ElementKind, Gradient, MAX_ELEMENTS, SCREEN_SIZE as SIZE, ScreenInput, ScreenMedia, ScreenRenderer,
    },
};

use crate::{
    canvas::{Canvas, MIDDLE, Pixel, rows, rows_mut},
    clock::{Clock, until_next_second},
    design::{Composer, Ground, Memory},
    dial::{Dial, Scale},
    glide::{Pace, STEP},
    jpeg,
    media::Media,
    painter::Painter,
    palette::Palette,
    scene::{Face, Picture, Scene},
    shade,
};

/// For a picture that never changes by itself. Finite, so that it is safe to add and to wait for.
const NEVER: Duration = Duration::from_secs(3600);

const QUALITY: u8 = 85;
/// What the ready-made pictures of one animation may take.
const MAX_ROUND: usize = 48 * 1024 * 1024;
/// Bound the lookup even for short films and rapidly changing readings.
const MAX_READINGS: usize = 16;

/// Draws a scene only when it changes. The preview glides for 600 ms. The device needs at most three new JPEGs
/// over 300 ms per reading.
pub struct Renderer {
    painter: Painter,
    memory: Memory,
    safe: Safe,
    canvas: Canvas,
    drawn: Option<Scene>,
    frame: Decoded,
    /// For `render_pixels`, and for a picture on its way to being turned.
    output: Vec<Pixel>,
    previewed: Option<Scene>,
    ready: Option<(Job, Arc<[u8]>)>,
    round: Round,
}

/// The design and the overlay on show, within their limits, whoever has made them. Nearly always they are the same as the last time.
#[derive(Default)]
struct Safe {
    given: Option<(Design, Vec<Element>)>,
    design: Design,
    overlay: Vec<Element>,
}

/// What decides a picture for the device.
#[derive(Clone, PartialEq)]
struct Job {
    scene: Scene,
    rotation: u16,
}

/// The last frame of the user's media that was needed.
#[derive(Default)]
struct Decoded {
    of: Option<Picture>,
    pixels: Vec<Pixel>,
}

/// The frame and the displayed number often come back. Keep the most recent numbers first, sharing one byte budget.
#[derive(Default)]
struct Round {
    of: Option<Job>,
    readings: VecDeque<Frames>,
}

#[derive(Default)]
struct Frames {
    value: Option<String>,
    pictures: HashMap<usize, Arc<[u8]>>,
    bytes: usize,
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

impl Renderer {
    pub fn new() -> Self {
        Self {
            painter: Painter::new(),
            memory: Memory::default(),
            safe: Safe::default(),
            canvas: Canvas::new(),
            drawn: None,
            frame: Decoded::default(),
            output: vec![[0; 4]; SIZE * SIZE],
            previewed: None,
            ready: None,
            round: Round::default(),
        }
    }

    pub(crate) fn compose(&mut self, input: &ScreenInput<'_>) -> Scene {
        self.compose_for(input, Pace::Preview)
    }

    fn compose_for(&mut self, input: &ScreenInput<'_>, pace: Pace) -> Scene {
        let config = input.config.on_show(input.time).0;
        self.safe.update(config);
        let (safe, memory) = (&self.safe, &mut self.memory);
        // Also those of the slides that are not on show, or they would begin with nothing each time.
        memory.keep_histories(elements(input.config).filter(|element| element.kind == ElementKind::Graph), input);
        let media = media(input);
        let picture = media.map(|(shared, media)| Picture { media: Arc::downgrade(shared), frame: media.at(input.time).0 });
        let mut dial = |id: &str| dial(input, config, id, memory.update(id, reading(input, id), input.time, pace));
        let mut phase = None;
        let face = match config.face {
            ScreenFace::Gauge => Face::Gauge(dial(&config.primary_sensor_id)),
            ScreenFace::Dual => Face::Dual(dial(&config.primary_sensor_id), dial(&config.secondary_sensor_id)),
            ScreenFace::Clock => Face::Clock(Clock::new(input.clock, config.clock_24_hour)),
            ScreenFace::Slides => Face::Message(["Nothing in the list", "Add something in noCUE"]),
            ScreenFace::Design if safe.design.elements.is_empty() && safe.design.background == Background::default() => {
                Face::Message(["No design yet", "Choose one in noCUE"])
            }
            ScreenFace::Image | ScreenFace::Design => {
                let reading = (config.face == ScreenFace::Image && config.show_reading).then(|| dial(&config.primary_sensor_id));
                let (composer, elements) = composer(input, config, safe);
                composer.update(elements, memory, pace);
                let parts = composer.parts(elements, memory);
                phase = parts.iter().any(|part| part.is_moving()).then(|| composer.phase());
                if config.face == ScreenFace::Image {
                    let is_missing = config.media_id.is_none() && media.is_none() && parts.is_empty();
                    Face::Image { backdrop: config.background, is_missing, picture, reading, overlay: parts }
                } else {
                    Face::Design { ground: ground(&safe.design, &composer), picture, parts }
                }
            }
        };
        memory.forget_glides_but(|id| uses(config, safe, id));
        let palette = match config.face {
            ScreenFace::Design => palette_of(&safe.design, media.is_some()),
            _ if media.is_some() => Palette::on_picture(config),
            _ => Palette::new(config),
        };
        Scene { palette, face, phase }
    }

    fn draw(&mut self, scene: &Scene, input: &ScreenInput<'_>) {
        if self.drawn.as_ref() == Some(scene) {
            return;
        }
        let picture = scene.picture().zip(media(input)).and_then(|(wanted, (_, media))| self.frame.read(wanted, media));
        self.painter.draw(&mut self.canvas, scene, picture);
        self.drawn = Some(scene.clone());
    }

    fn make(&mut self, job: &Job, input: &ScreenInput<'_>) -> Arc<[u8]> {
        // A frame that is shown as it is was already made for the screen when the file was loaded.
        if let (Face::Image { picture: Some(picture), reading: None, backdrop, overlay, .. }, 0) = (&job.scene.face, job.rotation)
            && overlay.is_empty()
            && let Some(jpeg) = media(input).and_then(|(_, media)| media.jpeg(picture.frame, *backdrop))
        {
            self.round = Round::default();
            return jpeg.clone();
        }
        let film = job.scene.picture().filter(|_| media(input).is_some_and(|(_, media)| media.frame_count() > 1));
        // When both a film and something else move, hardly any two frames are the same.
        let animated = match (film, job.scene.phase) {
            (Some(picture), None) => Some(picture.frame),
            (None, Some(phase)) => Some(phase.into()),
            _ => None,
        };
        if let Some(jpeg) = self.round.find(job, animated) {
            return jpeg;
        }
        self.draw(&job.scene, input);
        let jpeg: Arc<[u8]> = if job.rotation == 0 {
            jpeg::encode(&self.canvas.pixels, QUALITY)
        } else {
            self.previewed = None; // it was in the same memory
            turned(&self.canvas.pixels, &mut self.output, job.rotation);
            jpeg::encode(&self.output, QUALITY)
        }
        .into();
        self.round.keep(animated, &jpeg);
        jpeg
    }
}

impl ScreenRenderer for Renderer {
    fn render_jpeg(&mut self, input: &ScreenInput<'_>) -> Arc<[u8]> {
        let rotation = if matches!(input.config.rotation, 90 | 180 | 270) { input.config.rotation } else { 0 };
        let job = Job { scene: self.compose_for(input, Pace::Device), rotation };
        if let Some((last, jpeg)) = &self.ready
            && *last == job
        {
            return jpeg.clone();
        }
        let jpeg = self.make(&job, input);
        self.ready = Some((job, jpeg.clone()));
        jpeg
    }

    fn render_pixels(&mut self, input: &ScreenInput<'_>) -> &[u8] {
        let scene = self.compose(input);
        if self.previewed.as_ref() != Some(&scene) {
            self.draw(&scene, input);
            cut_round(&self.canvas.pixels, &mut self.output);
            self.previewed = Some(scene);
        }
        self.output.as_flattened()
    }

    fn next_change(&self, input: &ScreenInput<'_>) -> Duration {
        let (config, left) = input.config.on_show(input.time);
        let of = |id: &str| {
            let shown = |time: Duration| dial(input, config, id, self.memory.glide(id).and_then(|glide| glide.at(time)));
            let now = shown(input.time);
            self.memory.glide(id).map_or(STEP, |glide| glide.next_change(id, input, |time| shown(time) == now))
        };
        let next = match config.face {
            ScreenFace::Gauge => of(&config.primary_sensor_id),
            ScreenFace::Dual => of(&config.primary_sensor_id).min(of(&config.secondary_sensor_id)),
            ScreenFace::Clock => until_next_second(input.clock),
            ScreenFace::Slides => NEVER,
            ScreenFace::Image | ScreenFace::Design => {
                let picture = media(input).map_or(NEVER, |(_, media)| media.at(input.time).1);
                let reading = if config.face == ScreenFace::Image && config.show_reading { of(&config.primary_sensor_id) } else { NEVER };
                // Not drawn yet, so nothing is known about it.
                let mut safe = Safe::default();
                let safe = if self.safe.is_of(config) { &self.safe } else { safe.update(config) };
                let (composer, elements) = composer(input, config, safe);
                picture.min(reading).min(composer.next_change(elements, &self.memory))
            }
        };
        next.min(left).min(NEVER)
    }
}

impl Safe {
    fn is_of(&self, config: &ScreenConfig) -> bool {
        self.given.as_ref().is_some_and(|(design, overlay)| *design == config.design && *overlay == config.overlay)
    }

    fn update(&mut self, config: &ScreenConfig) -> &Self {
        if !self.is_of(config) {
            self.given = Some((config.design.clone(), config.overlay.clone()));
            self.design = config.design.clone().within_limits();
            self.overlay = Element::all_within_limits(config.overlay.clone());
        }
        self
    }
}

impl Decoded {
    fn read(&mut self, wanted: &Picture, media: &Media) -> Option<&[Pixel]> {
        if self.of.as_ref() != Some(wanted) {
            self.pixels.resize(SIZE * SIZE, [0; 4]);
            self.of = media.read(wanted.frame, &mut self.pixels).then(|| wanted.clone());
        }
        self.of.is_some().then_some(&self.pixels)
    }
}

impl Round {
    /// Everything else, including the label, unit, rotation and media identity, must still match.
    fn find(&mut self, job: &Job, frame: Option<usize>) -> Option<Arc<[u8]>> {
        let Some(frame) = frame else {
            *self = Self::default();
            return None;
        };
        let mut of = Job { scene: job.scene.standing_still(), rotation: job.rotation };
        let value = match &mut of.scene.face {
            Face::Image { reading: Some(dial), .. } => dial.value.take(),
            _ => None,
        };
        if self.of.as_ref() != Some(&of) {
            self.of = Some(of);
            self.readings.clear();
        }
        if self.readings.front().is_none_or(|frames| frames.value != value) {
            let found = self.readings.iter().position(|frames| frames.value == value).and_then(|i| self.readings.remove(i));
            self.readings.push_front(found.unwrap_or_else(|| Frames { value, ..Frames::default() }));
            self.readings.truncate(MAX_READINGS);
        }
        self.readings.front()?.pictures.get(&frame).cloned()
    }

    fn keep(&mut self, frame: Option<usize>, jpeg: &Arc<[u8]>) {
        let Some(frame) = frame else { return };
        let mut bytes: usize = self.readings.iter().map(|frames| frames.bytes).sum();
        // Keep the part already cached even when this one film is larger than the budget.
        while self.readings.len() > 1 && bytes + jpeg.len() > MAX_ROUND {
            if let Some(oldest) = self.readings.pop_back() {
                bytes -= oldest.bytes;
            }
        }
        if bytes + jpeg.len() <= MAX_ROUND
            && let Some(current) = self.readings.front_mut()
        {
            current.bytes += jpeg.len();
            current.pictures.insert(frame, jpeg.clone());
        }
    }
}

#[test]
fn cached_readings_share_one_memory_limit() {
    let mut round = Round::default();
    let job = |value: &str| {
        let reading = Some(Dial { value: Some(value.into()), ..Dial::default() });
        let palette = Palette::new(&ScreenConfig::default());
        let face = Face::Image { backdrop: palette.back, is_missing: false, picture: None, reading, overlay: vec![] };
        Job { scene: Scene { palette, face, phase: None }, rotation: 0 }
    };
    // Sharing one allocation between all frames exercises the budget without spending 48 MiB on the test.
    let jpeg: Arc<[u8]> = vec![0; 256 * 1024].into();
    let capacity = MAX_ROUND / jpeg.len();
    let first = job("32");
    for frame in 0..capacity {
        assert!(round.find(&first, Some(frame)).is_none());
        round.keep(Some(frame), &jpeg);
    }
    assert_eq!(Arc::strong_count(&jpeg), 1 + capacity);
    assert!(round.find(&job("33"), Some(0)).is_none());
    round.keep(Some(0), &jpeg);
    assert_eq!(Arc::strong_count(&jpeg), 2);
    assert!(round.find(&first, Some(0)).is_none());
}

/// The picture on show, if there is one. Media from another crate cannot be drawn and count as none.
fn media<'a>(input: &ScreenInput<'a>) -> Option<(&'a Arc<dyn ScreenMedia>, &'a Media)> {
    let face = input.config.on_show(input.time).0.face;
    let shared = input.media.filter(|_| matches!(face, ScreenFace::Image | ScreenFace::Design))?;
    Some((shared, shared.as_any().downcast_ref()?))
}

/// And the elements it is for.
fn composer<'a>(input: &'a ScreenInput<'a>, config: &ScreenConfig, safe: &'a Safe) -> (Composer<'a>, &'a [Element]) {
    let (is_picture, is_24_hour) = (media(input).is_some(), config.clock_24_hour);
    if config.face == ScreenFace::Design {
        let design = &safe.design;
        let palette = palette_of(design, is_picture);
        let shadow = is_picture.then(|| palette.shadow());
        return (Composer { input, is_24_hour, palette, shapes: [design.accent, design.second], shadow }, &design.elements);
    }
    let palette = if is_picture { Palette::on_picture(config) } else { Palette::new(config) };
    let shadow = is_picture.then(|| palette.shadow());
    (Composer { input, is_24_hour, palette, shapes: [palette.accent, palette.second], shadow }, &safe.overlay)
}

fn palette_of(design: &Design, is_picture: bool) -> Palette {
    let Background { color, second, gradient, .. } = design.background;
    match gradient {
        _ if is_picture => Palette::on_shaded(design.accent, design.text),
        Gradient::Down => Palette::on(design.accent, design.text, shade::mix(color, second, 0.5)),
        // Most of what is written is near the middle.
        Gradient::None | Gradient::Round => Palette::on(design.accent, design.text, color),
    }
}

fn ground(design: &Design, composer: &Composer<'_>) -> Ground {
    let Background { color, second, gradient, pattern, dim, .. } = design.background;
    let line = shade::mix(color, composer.palette.accent, 0.35);
    Ground { color, second, gradient, pattern, line, light: 1.0 - f32::from(dim) / 100.0 }
}

/// Of everything that is ever on show with these settings.
fn elements(config: &ScreenConfig) -> impl Iterator<Item = &Element> {
    fn of(screen: &ScreenConfig) -> &[Element] {
        match screen.face {
            ScreenFace::Image => &screen.overlay,
            ScreenFace::Design => &screen.design.elements,
            _ => &[],
        }
    }
    let slides = if config.face == ScreenFace::Slides { config.slides.as_slice() } else { &[] };
    let screens = slides.iter().take(MAX_SLIDES).map(|slide| &slide.screen).chain([config]);
    screens.flat_map(|screen| of(screen).iter().take(MAX_ELEMENTS))
}

/// Whether what is on show has anything to do with a sensor.
fn uses(config: &ScreenConfig, safe: &Safe, id: &str) -> bool {
    let is_in = |elements: &[Element]| elements.iter().any(|element| element.sensor_id == id);
    match config.face {
        ScreenFace::Gauge => config.primary_sensor_id == id,
        ScreenFace::Dual => config.primary_sensor_id == id || config.secondary_sensor_id == id,
        ScreenFace::Image => (config.show_reading && config.primary_sensor_id == id) || is_in(&safe.overlay),
        ScreenFace::Design => is_in(&safe.design.elements),
        ScreenFace::Clock | ScreenFace::Slides => false,
    }
}

fn reading(input: &ScreenInput<'_>, id: &str) -> Option<f64> {
    input.sensors.get(id).filter(|value| value.is_finite())
}

fn dial(input: &ScreenInput<'_>, config: &ScreenConfig, id: &str, reading: Option<f64>) -> Dial {
    let dial = Scale::of(id, input.sensor_info).read(reading, input.fahrenheit);
    // On a picture there is no arc, so what it would show must not count as a change.
    if config.face == ScreenFace::Image { Dial { fill: 0, heat: 0, ..dial } } else { dial }
}

/// Clockwise.
fn turned(from: &[Pixel], to: &mut [Pixel], degrees: u16) {
    if degrees == 180 {
        to.iter_mut().zip(from.iter().rev()).for_each(|(to, from)| *to = *from);
        return;
    }
    for (y, row) in rows_mut(to).enumerate() {
        // A row of the result is a column of the original: upwards, or downwards.
        if degrees == 90 {
            row.iter_mut().rev().zip(from[y..].iter().step_by(SIZE)).for_each(|(to, from)| *to = *from);
        } else {
            row.iter_mut().zip(from[SIZE - 1 - y..].iter().step_by(SIZE)).for_each(|(to, from)| *to = *from);
        }
    }
}

/// Clear outside the circle, so that a preview looks like the screen.
pub(crate) fn cut_round(from: &[Pixel], to: &mut [Pixel]) {
    for (y, (row, source)) in rows_mut(to).zip(rows(from)).enumerate() {
        let dy = y as f32 + 0.5 - MIDDLE;
        let half = |radius: f32| (radius * radius - dy * dy).max(0.0).sqrt();
        // Everything up to `whole` pixels from the middle is inside, and everything from `none` on is outside.
        let (whole, none) = (half(MIDDLE - 1.0) as usize, (half(MIDDLE + 1.0) as usize + 1).min(SIZE / 2));
        let middle = SIZE / 2;
        row[..middle - none].fill([0; 4]);
        row[middle + none..].fill([0; 4]);
        row[middle - whole..middle + whole].copy_from_slice(&source[middle - whole..middle + whole]);
        for x in (middle - none..middle - whole).chain(middle + whole..middle + none) {
            let dx = x as f32 + 0.5 - MIDDLE;
            let cover = (MIDDLE + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            let part = (cover * 256.0) as u16;
            row[x] = source[x].map(|v| ((u16::from(v) * part) >> 8) as u8);
        }
    }
}
