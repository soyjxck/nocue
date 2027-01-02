// SPDX-License-Identifier: GPL-3.0-or-later
//! The pump screen's picture, drawn by the same code as the real one. Only works while somebody is looking.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use nocue_core::{
    config::{ScreenConfig, ScreenFace},
    ipc::Request,
    limit::Stop,
    screen::{Framing, MediaLoader, SCREEN_SIZE, ScreenInput, ScreenMedia, ScreenRenderer},
    sensor::SensorSnapshot,
};
use nocue_window::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::{app::Core, logic::session::Link, stage::Face};

/// Never faster than the real screen.
const FASTEST: Duration = Duration::from_millis(33);
const SLOWEST: Duration = Duration::from_secs(1);

/// No two pictures have the same number, whichever screen they are for.
fn new_version() -> u32 {
    static LAST: AtomicU32 = AtomicU32::new(0);
    LAST.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default)]
pub struct Preview {
    renderer: Option<Box<dyn ScreenRenderer>>,
    /// The file of the picture that is shown, by its id in the library. It is read once, and then cut anew for each framing.
    file: Option<(String, Arc<[u8]>)>,
    /// The picture that is shown or on its way.
    wanted: Option<Wanted>,
    media: Option<Arc<dyn ScreenMedia>>,
    problem: String,
    drawn: Option<Drawn>,
    version: u32,
}

/// The last picture.
struct Drawn {
    size: u32,
    pixels: Vec<u8>,
    image: Image,
}

struct Wanted {
    id: String,
    framing: Framing,
    stop: Stop,
    connection: u64,
}

impl Drop for Wanted {
    fn drop(&mut self) {
        // A large GIF takes a moment. Nobody waits for this one any more.
        self.stop.request();
    }
}

impl Preview {
    /// Why the chosen picture can't be shown, if it can't.
    pub fn problem(&self) -> &str {
        &self.problem
    }

    pub fn is_loading(&self) -> bool {
        self.wanted.is_some() && self.media.is_none() && self.problem.is_empty()
    }

    /// Another page is on show. The renderer and the decoded picture are the largest things the app holds.
    pub fn rest(&mut self) {
        *self = Self::default();
    }

    /// The picture for a circle of this many pixels, and how soon it changes. `None` until the settings have arrived. `screen` is the one
    /// that is shown, or nothing for what all of them share.
    pub fn draw(&mut self, core: &Core, screen: Option<&str>, size: u32) -> Option<(Image, Duration)> {
        let config = core.session.screen_of(screen)?;
        self.follow_media(core, config);
        let input = ScreenInput {
            config,
            sensors: core.session.readings(),
            sensor_info: core.session.state().map_or(&[], |s| &s.sensors),
            media: self.media.as_ref(),
            clock: (core.clock.wall)(),
            time: core.now(),
            fahrenheit: core.session.fahrenheit(),
        };
        let renderer = self.renderer.get_or_insert_with(core.parts.new_screen_renderer);
        let pixels = fit(renderer.render_pixels(&input), size);
        let next = renderer.next_change(&input).clamp(FASTEST, SLOWEST);
        // The same picture as before stays the same image, so that the window has nothing to draw again.
        if let Some(drawn) = self.drawn.as_ref().filter(|drawn| drawn.size == size && drawn.pixels == pixels) {
            return Some((drawn.image.clone(), next));
        }
        let image = to_image(&pixels, size);
        self.version = new_version();
        self.drawn = Some(Drawn { size, pixels, image: image.clone() });
        Some((image, next))
    }

    /// The last picture once more, for drawing it into another one.
    pub fn face(&self) -> Option<Face<'_>> {
        self.drawn.as_ref().map(|drawn| Face { pixels: &drawn.pixels, size: drawn.size, version: self.version })
    }

    /// Gets the picture that the settings ask for at this moment, laid out the way it will be on the screen.
    fn follow_media(&mut self, core: &Core, config: &ScreenConfig) {
        let picture = config.picture(core.now());
        if picture.is_some() && core.session.link() != Link::Connected {
            return;
        }
        let connection = core.session.connection();
        if picture.map(|(id, framing)| (id, framing, connection)) == self.wanted.as_ref().map(|w| (w.id.as_str(), w.framing, w.connection))
        {
            return;
        }
        let is_same = picture.is_some_and(|(id, _)| self.wanted.as_ref().is_some_and(|w| w.id == id));
        // The same picture in another place: the old one stays on show until the new one is ready, so that nothing flickers.
        if !is_same {
            self.media = None;
        }
        self.problem.clear();
        let Some((id, framing)) = picture else {
            self.wanted = None;
            return;
        };
        let stop = Stop::new();
        self.wanted = Some(Wanted { id: id.into(), framing, stop: stop.clone(), connection });
        let cancelled = stop.clone();
        let known = self.file.as_ref().filter(|(of, _)| of == id).map(|(_, file)| file.clone());
        let (service, loader, id) = (core.parts.service.clone(), core.parts.media.clone(), id.to_string());
        let request = Request::GetMedia { id: id.clone() };
        core.mail.run(
            move || {
                let file = match known {
                    Some(file) => file,
                    None => service.call(request, None)?.1.unwrap_or_default().into(),
                };
                Ok((loader.load_framed(&file, framing, &stop), file))
            },
            move |app, result| {
                let Some(open) = &mut app.open else { return };
                let preview = &mut open.preview;
                // The user can choose the same picture and framing again before a stopped decoder returns.
                if cancelled.is_requested() || app.core.session.connection() != connection {
                    return;
                }
                let media = result.and_then(|(media, file)| {
                    preview.file = Some((id, file));
                    media
                });
                match media {
                    Ok(media) => {
                        preview.problem.clear();
                        preview.media = Some(media);
                    }
                    Err(problem) => preview.problem = problem,
                }
            },
        );
    }
}

/// Stills of the pump screens in sight, for where they are only a detail, by screen and size.
#[derive(Default)]
pub struct Stills(BTreeMap<(String, u32), Still>);

impl Stills {
    pub fn rest(&mut self) {
        self.0.clear();
    }

    /// `wanted` says which screen goes where, and how large it is there. One that has nothing to show yet is left out.
    pub fn draw(&mut self, core: &Core, wanted: &[(usize, String, u32)]) -> Vec<(usize, Face<'_>)> {
        let is = |(id, size): &(String, u32), of: &(usize, String, u32)| *id == of.1 && *size == of.2;
        self.0.retain(|key, _| wanted.iter().any(|of| is(key, of)));
        for (_, screen, size) in wanted {
            self.0.entry((screen.clone(), *size)).or_default().update(core, screen, *size);
        }
        wanted.iter().filter_map(|of| Some((of.0, self.0.iter().find(|(key, _)| is(key, of))?.1.face(of.2)?))).collect()
    }
}

/// It holds one small picture and nothing else: a moving picture is opened once, in the background, and let go of again.
#[derive(Default)]
struct Still {
    renderer: Option<Box<dyn ScreenRenderer>>,
    /// What the picture shows: the settings and its size. The readings only count where they can be seen.
    of: Option<(ScreenConfig, u32)>,
    asked: Option<(ScreenConfig, u32)>,
    connection: u64,
    /// The time of the readings it was drawn with, whether there were any, and when it looks different without new ones.
    drawn_with: (Duration, bool),
    due: Duration,
    pixels: Vec<u8>,
    version: u32,
}

impl Still {
    /// `None` while there is nothing to show yet.
    fn face(&self, size: u32) -> Option<Face<'_>> {
        (self.of.as_ref()?.1 == size).then_some(Face { pixels: &self.pixels, size, version: self.version })
    }

    fn update(&mut self, core: &Core, screen: &str, size: u32) {
        let Some(config) = core.session.screen_now(screen) else { return };
        // A failed request waits for the next connection, even if the picture didn't change.
        if self.connection != core.session.connection() {
            self.connection = core.session.connection();
            self.asked = None;
        }
        let wanted = (config.clone(), size);
        if config.picture(core.now()).is_some() {
            if core.session.link() == Link::Connected && self.of.as_ref() != Some(&wanted) && self.asked.as_ref() != Some(&wanted) {
                self.ask(core, screen, wanted);
            }
        } else {
            self.asked = None;
            let (now, readings) = (core.now(), core.session.readings());
            let with = (readings.at, readings.values.is_empty());
            if self.of.as_ref() == Some(&wanted) && self.drawn_with == with && now < self.due {
                return;
            }
            let input = ScreenInput {
                config,
                sensors: core.session.readings(),
                sensor_info: core.session.state().map_or(&[], |s| &s.sensors),
                media: None,
                clock: (core.clock.wall)(),
                time: core.now(),
                fahrenheit: core.session.fahrenheit(),
            };
            let renderer = self.renderer.get_or_insert_with(core.parts.new_screen_renderer);
            let pixels = fit(renderer.render_pixels(&input), size);
            (self.drawn_with, self.due) = (with, now + renderer.next_change(&input).max(SLOWEST));
            self.take(wanted, pixels);
        }
    }

    fn take(&mut self, of: (ScreenConfig, u32), pixels: Vec<u8>) {
        if self.pixels != pixels {
            self.version = new_version();
            self.pixels = pixels;
        }
        self.of = Some(of);
    }

    fn ask(&mut self, core: &Core, screen: &str, wanted: (ScreenConfig, u32)) {
        let Some((id, framing)) = wanted.0.picture(core.now()).map(|(id, framing)| (id.to_string(), framing)) else { return };
        self.asked = Some(wanted.clone());
        let (service, loader, new_renderer) = (core.parts.service.clone(), core.parts.media.clone(), core.parts.new_screen_renderer);
        let (readings, info) = (core.session.readings().clone(), core.session.state().map(|s| s.sensors.clone()).unwrap_or_default());
        let (clock, time, fahrenheit) = ((core.clock.wall)(), core.now(), core.session.fahrenheit());
        let (config, size) = wanted.clone();
        let key = (screen.to_string(), size);
        let connection = self.connection;
        core.mail.run(
            move || {
                let file = service.call(Request::GetMedia { id }, None)?.1.unwrap_or_default();
                let media = loader.load_framed(&file, framing, &Stop::new())?;
                let input =
                    ScreenInput { config: &config, sensors: &readings, sensor_info: &info, media: Some(&media), clock, time, fahrenheit };
                Ok(fit(new_renderer().render_pixels(&input), size))
            },
            move |app, pixels| {
                let Some(still) = app.open.as_mut().and_then(|open| open.stills.0.get_mut(&key)) else { return };
                // Something else may have been chosen meanwhile.
                if let (Ok(pixels), true) = (pixels, still.connection == connection && still.asked.as_ref() == Some(&wanted)) {
                    still.take(wanted, pixels);
                }
            },
        );
    }
}

/// What a face would look like with these settings, as small as a tile. Without a picture of its own from the library.
pub fn portrait(core: &Core, config: &ScreenConfig, size: u32) -> Image {
    let input = ScreenInput {
        config,
        sensors: core.session.readings(),
        sensor_info: core.session.state().map_or(&[], |s| &s.sensors),
        media: None,
        clock: (core.clock.wall)(),
        time: core.now(),
        fahrenheit: core.session.fahrenheit(),
    };
    // A renderer of its own: readings glide from one picture to the next, and these have nothing to do with each other.
    to_image(&fit((core.parts.new_screen_renderer)().render_pixels(&input), size), size)
}

/// A picture for a tile of the library. Decodes the whole file, so not for the window's thread.
pub fn thumbnail(
    loader: &dyn MediaLoader,
    new_renderer: fn() -> Box<dyn ScreenRenderer>,
    file: &[u8],
    size: u32,
) -> Result<Vec<u8>, String> {
    let media = loader.load(file, &Stop::new())?;
    let config = ScreenConfig { face: ScreenFace::Image, media_id: Some(String::new()), ..Default::default() };
    let input = ScreenInput {
        config: &config,
        sensors: &SensorSnapshot::default(),
        sensor_info: &[],
        media: Some(&media),
        clock: Default::default(),
        time: Duration::ZERO,
        fahrenheit: false,
    };
    Ok(fit(new_renderer().render_pixels(&input), size))
}

pub fn to_image(pixels: &[u8], size: u32) -> Image {
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(size, size);
    let target = buffer.make_mut_bytes();
    if target.len() == pixels.len() {
        target.copy_from_slice(pixels);
    }
    Image::from_rgba8_premultiplied(buffer)
}

/// In a large window a pixel of the screen is more than one here. Between two of them it is a mixture.
fn enlarge(source: &[u8], size: usize) -> Vec<u8> {
    const LAST: usize = SCREEN_SIZE - 1;
    let places: Vec<(usize, usize, u32)> = (0..size)
        .map(|i| {
            let at = ((i as f32 + 0.5) * SCREEN_SIZE as f32 / size as f32 - 0.5).clamp(0.0, LAST as f32);
            (at as usize, (at as usize + 1).min(LAST), (at.fract() * 256.0) as u32)
        })
        .collect();
    let mix = |a: u32, b: u32, part: u32| a * (256 - part) + b * part;
    let mut target = Vec::with_capacity(size * size * 4);
    for (above, below, down) in &places {
        let (above, below) = (&source[above * SCREEN_SIZE * 4..], &source[below * SCREEN_SIZE * 4..]);
        for (left, right, across) in &places {
            for i in 0..4 {
                let row = |row: &[u8]| mix(u32::from(row[left * 4 + i]), u32::from(row[right * 4 + i]), *across);
                target.push(((mix(row(above), row(below), *down) + (1 << 15)) >> 16) as u8);
            }
        }
    }
    target
}

/// Every new pixel is the average of the ones it covers, so that thin lines and small text survive. Premultiplied, like the source.
fn fit(source: &[u8], size: u32) -> Vec<u8> {
    const FROM: usize = SCREEN_SIZE;
    let size = (size as usize).max(1);
    if source.len() < FROM * FROM * 4 {
        return vec![0; size * size * 4];
    }
    if size == FROM {
        return source.to_vec();
    }
    if size > FROM {
        return enlarge(source, size);
    }
    // In steps of 1/256 of a source pixel, which is plenty for eight bits a colour.
    const UNIT: usize = 256;
    let spans: Vec<Vec<(usize, u32)>> = (0..size)
        .map(|i| {
            let (from, to) = (i * FROM * UNIT / size, (i + 1) * FROM * UNIT / size);
            (from / UNIT..to.div_ceil(UNIT)).map(|p| (p, ((p + 1) * UNIT).min(to).saturating_sub((p * UNIT).max(from)) as u32)).collect()
        })
        .collect();
    let mut target = Vec::with_capacity(size * size * 4);
    // First along the rows that one new row covers, then across.
    let mut row = vec![[0u32; 4]; FROM];
    for span in &spans {
        row.fill([0; 4]);
        let mut height = 0;
        for (y, weight) in span {
            height += weight;
            for (sum, pixel) in row.iter_mut().zip(source[y * FROM * 4..(y + 1) * FROM * 4].as_chunks::<4>().0) {
                for (sum, value) in sum.iter_mut().zip(pixel) {
                    *sum += u32::from(*value) * weight;
                }
            }
        }
        for span in &spans {
            let mut sum = [0u64; 4];
            let mut width = 0;
            for (x, weight) in span {
                width += weight;
                for (sum, value) in sum.iter_mut().zip(row[*x]) {
                    *sum += u64::from(value) * u64::from(*weight);
                }
            }
            let area = (u64::from(width) * u64::from(height)).max(1);
            target.extend(sum.map(|s| u8::try_from((s + area / 2) / area).unwrap_or(u8::MAX)));
        }
    }
    target
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_picture_requests_retry_only_on_a_new_connection() {
        use crate::{demo::service::Case, tests::scene};
        let demo = scene(Case::Normal);
        let config = ScreenConfig { face: ScreenFace::Image, media_id: Some(format!("{:032x}", 1)), ..Default::default() };
        demo.service.set_config(|c| {
            c.screens.insert("lcd".into(), config.clone());
        });
        demo.ui.settle();
        let get_count = || demo.service.take_asked().iter().filter(|r| matches!(r, Request::GetMedia { .. })).count();
        let mut still = Still::default();
        demo.ui.with(|app| {
            let open = app.open.as_mut().unwrap();
            open.preview.follow_media(&app.core, &config);
            still.update(&app.core, "lcd", 32);
        });
        demo.ui.settle();
        assert_eq!(get_count(), 2);
        assert!(demo.ui.with(|app| !app.open.as_ref().unwrap().preview.problem().is_empty()));
        demo.service.add_samples();
        demo.ui.with(|app| {
            app.open.as_mut().unwrap().preview.follow_media(&app.core, &config);
            still.update(&app.core, "lcd", 32);
        });
        assert_eq!(get_count(), 0);
        demo.service.connect(false);
        demo.service.connect(true);
        demo.ui.settle();
        demo.ui.with(|app| {
            app.open.as_mut().unwrap().preview.follow_media(&app.core, &config);
            still.update(&app.core, "lcd", 32);
            assert_eq!(still.connection, app.core.session.connection());
        });
        demo.ui.settle();
        assert_eq!(get_count(), 2);
        demo.ui.with(|app| {
            let preview = &app.open.as_ref().unwrap().preview;
            assert!(preview.problem().is_empty() && preview.media.is_some());
        });
    }

    #[test]
    fn selecting_the_same_picture_again_ignores_the_cancelled_result() {
        use crate::{demo::service::Case, tests::scene};
        let demo = scene(Case::Normal);
        let picture = ScreenConfig { face: ScreenFace::Image, media_id: Some(format!("{:032x}", 1)), ..Default::default() };
        demo.ui.with(|app| app.open.as_mut().unwrap().preview.follow_media(&app.core, &picture));
        demo.service.add_samples();
        demo.ui.with(|app| {
            let old_answer = app.core.mail.collect().unwrap();
            let preview = &mut app.open.as_mut().unwrap().preview;
            preview.rest();
            preview.follow_media(&app.core, &picture);
            old_answer(app);
            assert!(app.open.as_ref().unwrap().preview.is_loading());
        });
        demo.ui.settle();
        demo.ui.with(|app| {
            let preview = &app.open.as_ref().unwrap().preview;
            assert!(preview.problem().is_empty() && preview.media.is_some());
        });
    }

    #[test]
    fn shrinking_keeps_the_average() {
        let plain = [10u8, 20, 30, 255].repeat(SCREEN_SIZE * SCREEN_SIZE);
        for size in [1, 72, 150, 222, 278, 479, 480] {
            let small = fit(&plain, size);
            assert_eq!(small.len(), (size * size * 4) as usize);
            assert!(small.as_chunks().0.iter().all(|p| *p == [10, 20, 30, 255]), "{size}");
        }
        // Black on the left, white on the right.
        let halves: Vec<u8> = (0..SCREEN_SIZE * SCREEN_SIZE)
            .flat_map(|i| if i % SCREEN_SIZE < SCREEN_SIZE / 2 { [0, 0, 0, 255] } else { [255; 4] })
            .collect();
        let small = fit(&halves, 3);
        assert_eq!([small[0], small[4], small[8]], [0, 128, 255]);
        assert_eq!(fit(&[], 2), [0; 16]);
    }
}
