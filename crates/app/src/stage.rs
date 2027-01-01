// SPDX-License-Identifier: GPL-3.0-or-later
//! The hardware as pictures: pumps, fans, strips, single lights and keyboards, laid out like the real ones and lit like them.
//!
//! What never changes is drawn once and kept for as long as the lights move. A frame only adds the light, so that thirty of them a second
//! cost little.

mod art;
mod layout;

use nocue_core::{
    color::Rgb,
    device::{ChannelKind, LedShape, LedZone, Place as Key},
};
use nocue_window::{Image, Rgba8Pixel, SharedPixelBuffer};

use art::Art;
pub use art::ring;
pub use layout::{Block, Layout, Place, Radiator, WORDS, arrange, grid, shelf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pump,
    Fan,
    Strip,
    /// A light that is just there, such as a logo.
    Dot,
    /// A keyboard or anything else with lights side by side, and how large all of it is, in hundredths of a key.
    Field {
        across: u16,
        down: u16,
    },
}

impl Kind {
    /// `turns` is what the light is in, if it is in a pump or a fan. The other rings go by their names, or by their size: that of a pump is
    /// the big one.
    pub fn of(zone: &LedZone, turns: Option<ChannelKind>) -> Self {
        let words = format!("{} {}", zone.id, zone.name).to_ascii_lowercase();
        match zone.shape {
            LedShape::Strip => Kind::Strip,
            LedShape::Dot => Kind::Dot,
            LedShape::Field => {
                let end = |of: fn(&Key) -> u16| zone.places.iter().map(of).max().unwrap_or(0).max(1);
                Kind::Field { across: end(|k| k.x.saturating_add(k.width)), down: end(|k| k.y.saturating_add(k.height)) }
            }
            LedShape::Ring => match turns {
                Some(ChannelKind::Pump) => Kind::Pump,
                Some(ChannelKind::Fan) => Kind::Fan,
                None if words.contains("fan") => Kind::Fan,
                None if words.contains("pump") || words.contains("block") || zone.count > 16 => Kind::Pump,
                None => Kind::Fan,
            },
        }
    }
}

/// What has to be known about a part to draw it.
#[derive(Clone, Copy)]
pub struct Part<'a> {
    pub kind: Kind,
    pub place: Place,
    /// None for one that has no lights.
    pub leds: usize,
    /// Where each LED of a field is.
    pub keys: &'a [Key],
}

/// The pump screen's picture: premultiplied, square, this many pixels wide. Every picture has a version of its own.
#[derive(Clone, Copy)]
pub struct Face<'a> {
    pub pixels: &'a [u8],
    pub size: u32,
    pub version: u32,
}

/// A part on the stage: which drawing it is, where its picture goes, and what that showed last.
struct Body {
    drawing: usize,
    place: Place,
    last: Option<Shown>,
}

#[derive(Clone)]
struct Shown {
    leds: Vec<Rgb>,
    face: Option<u32>,
    /// A pump without what is on its screen, which changes more often than its lights do.
    bare: Option<SharedPixelBuffer<Rgba8Pixel>>,
    image: Image,
}

/// What a drawing is made from, and the drawing while it is needed.
struct Drawing {
    kind: Kind,
    width: usize,
    height: usize,
    leds: usize,
    keys: Vec<Key>,
    scale: f32,
    art: Option<Art>,
}

/// All parts at one size. Make a new one when the size, the scale or the parts change.
#[derive(Default)]
pub struct Stage {
    bodies: Vec<Body>,
    /// Parts of the same kind and size share one.
    drawings: Vec<Drawing>,
    /// How many frames in a row had no new light in them.
    idle: u32,
}

impl Stage {
    pub fn new(parts: &[Part<'_>], scale: f32) -> Self {
        let mut stage = Self::default();
        for part in parts {
            stage.add(part, scale);
        }
        stage
    }

    fn add(&mut self, part: &Part<'_>, scale: f32) {
        let Part { kind, place, leds, keys } = *part;
        // On whole pixels, so that the picture isn't scaled, and an even number of them, so that it has a middle. Never nothing, however
        // small the window is for a moment.
        let pixels = |size: f32| ((size * scale / 2.0).round() as usize).max(1) * 2;
        let (width, height) = (pixels(place.width), pixels(place.height));
        // Two fields may have their keys in other places.
        let same = |d: &Drawing| d.kind == kind && d.leds == leds && (d.width, d.height) == (width, height) && keys.is_empty();
        let drawing = self.drawings.iter().position(same).unwrap_or_else(|| {
            self.drawings.push(Drawing { kind, width, height, leds, keys: keys.to_vec(), scale, art: None });
            self.drawings.len() - 1
        });
        let start = |at: f32, wanted: f32, size: usize| ((at + wanted / 2.0) * scale - size as f32 / 2.0).round() / scale;
        let place = Place {
            x: start(place.x, place.width, width),
            y: start(place.y, place.height, height),
            width: width as f32 / scale,
            height: height as f32 / scale,
        };
        self.bodies.push(Body { drawing, place, last: None });
    }

    /// Where the picture of each part goes, in logical pixels.
    pub fn places(&self) -> impl Iterator<Item = Place> {
        self.bodies.iter().map(|body| body.place)
    }

    /// How large the picture of the screen on this pump has to be. `None` if it is no pump.
    pub fn face_size(&self, part: usize) -> Option<u32> {
        let drawing = &self.drawings[self.bodies.get(part)?.drawing];
        // As even as the pump, so that it sits in its middle.
        (drawing.kind == Kind::Pump).then(|| (drawing.width as f32 * art::SCREEN / 2.0).round() as u32 * 2)
    }

    /// One frame: a picture of each part. `leds` are the colours, in the order the parts were given. A part that looks like it did
    /// before keeps its picture, and parts that look the same share one. `faces` are what the screens on the pumps show.
    pub fn draw(&mut self, leds: &[&[Rgb]], faces: &[(usize, Face<'_>)]) -> Vec<Image> {
        self.idle = self.idle.saturating_add(1);
        for i in 0..self.bodies.len() {
            let (done, rest) = self.bodies.split_at_mut(i);
            let Some(body) = rest.first_mut() else { break };
            let leds = leds.get(i).copied().unwrap_or_default();
            let face = faces.iter().find(|(pump, _)| *pump == i).map(|(_, face)| face);
            let is_it = |shown: &Shown| shown.leds == leds && shown.face == face.map(|f| f.version);
            if body.last.as_ref().is_some_and(is_it) {
                continue;
            }
            let others = done.iter().filter(|other| other.drawing == body.drawing).filter_map(|other| other.last.as_ref());
            if let Some(same) = others.into_iter().find(|shown| is_it(shown)) {
                body.last = Some(same.clone());
                continue;
            }
            let drawing = &mut self.drawings[body.drawing];
            let bare = body.last.take().filter(|shown| shown.leds == leds).and_then(|shown| shown.bare).unwrap_or_else(|| {
                self.idle = 0;
                drawing.art().draw(leds)
            });
            let mut picture = bare.clone();
            if let Some(face) = face.filter(|_| drawing.kind == Kind::Pump) {
                art::show_face(&mut picture, face);
            }
            body.last = Some(Shown {
                leds: leds.to_vec(),
                face: face.map(|f| f.version),
                bare: (drawing.kind == Kind::Pump).then_some(bare),
                image: Image::from_rgba8_premultiplied(picture),
            });
        }
        self.bodies.iter().map(|body| body.last.as_ref().map(|shown| shown.image.clone()).unwrap_or_default()).collect()
    }

    /// The drawings are much larger than the pictures. After this many frames without new light they aren't worth keeping.
    pub fn let_go(&mut self, after: u32) {
        if self.idle >= after {
            for drawing in &mut self.drawings {
                drawing.art = None;
            }
        }
    }
}

impl Drawing {
    fn art(&mut self) -> &Art {
        let Self { kind, width, height, leds, keys, scale, art } = self;
        art.get_or_insert_with(|| Art::new(*kind, *width, *height, *leds, keys, *scale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = Rgb::new(255, 0, 0);
    const GREEN: Rgb = Rgb::new(0, 255, 0);
    const BLUE: Rgb = Rgb::new(0, 0, 255);

    /// The colour at a place, from -1 to 1 in both directions.
    fn at(image: &Image, x: f32, y: f32) -> Rgb {
        let pixels = image.to_rgba8_premultiplied().expect("made from pixels");
        let place = |at: f32, size: u32| (((at + 1.0) / 2.0 * size as f32) as u32).min(size - 1) as usize;
        let pixel = pixels.as_slice()[place(y, pixels.height()) * pixels.width() as usize + place(x, pixels.width())];
        Rgb::new(pixel.r, pixel.g, pixel.b)
    }

    fn pixels(image: &Image) -> Vec<Rgba8Pixel> {
        image.to_rgba8_premultiplied().expect("made from pixels").as_slice().to_vec()
    }

    fn stage(kinds: &[(Kind, usize)], scale: f32) -> Stage {
        let block = Block { kinds: kinds.iter().map(|k| k.0).collect(), radiators: Vec::new() };
        let layout = arrange(&[block], (900.0, 260.0), 0.0);
        let parts: Vec<_> = kinds
            .iter()
            .zip(&layout.parts)
            .map(|((kind, leds), place)| Part { kind: *kind, place: *place, leds: *leds, keys: &[] })
            .collect();
        Stage::new(&parts, scale)
    }

    #[test]
    fn leds_light_up_where_they_are() {
        let mut stage = stage(&[(Kind::Pump, 24), (Kind::Fan, 8), (Kind::Strip, 10), (Kind::Dot, 1)], 1.0);
        let mut leds = [vec![Rgb::BLACK; 24], vec![Rgb::BLACK; 8], vec![Rgb::BLACK; 10], vec![RED]];
        // Red at the top of the pump, green on the right of the fan, blue at the bottom of the memory.
        leds[0][0] = RED;
        leds[1][2] = GREEN;
        leds[2][9] = BLUE;
        let pictures = stage.draw(&leds.each_ref().map(Vec::as_slice), &[]);
        let (top, bottom) = (at(&pictures[0], 0.0, -0.855), at(&pictures[0], 0.0, 0.855));
        assert!(top.r > 200 && top.g < 90 && bottom.r < 90, "{top} {bottom}");
        assert!(at(&pictures[1], 0.872, 0.0).g > 200 && at(&pictures[1], -0.872, 0.0).g < 90);
        assert!(at(&pictures[2], 0.0, 0.9).b > 200 && at(&pictures[2], 0.0, -0.9).b < 90);
        assert!(at(&pictures[3], 0.0, 0.0).r > 200);
    }

    #[test]
    fn a_key_lights_up_where_it_is() {
        // Two keys, the second one to the right.
        let key = |x| Key { x, y: 0, width: 100, height: 100 };
        let kind = Kind::Field { across: 200, down: 100 };
        let place = Place { x: 0.0, y: 0.0, width: 200.0, height: 100.0 };
        let mut stage = Stage::new(&[Part { kind, place, leds: 2, keys: &[key(0), key(100)] }], 1.0);
        let pictures = stage.draw(&[&[Rgb::BLACK, GREEN]], &[]);
        assert!(at(&pictures[0], 0.45, 0.0).g > 200 && at(&pictures[0], -0.45, 0.0).g < 90);
    }

    #[test]
    fn pictures_are_only_drawn_when_something_changed() {
        let mut stage = stage(&[(Kind::Pump, 24), (Kind::Fan, 8), (Kind::Fan, 8), (Kind::Fan, 8)], 1.25);
        let (ring, red, green) = (vec![BLUE; 24], vec![RED; 8], vec![GREEN; 8]);
        let first = stage.draw(&[&ring, &red, &red, &green], &[]);
        assert!(first[1] == first[2] && first[2] != first[3], "equal fans share a picture");
        assert_eq!(stage.draw(&[&ring, &red, &red, &green], &[]), first);
        // One fan changes: the others keep theirs. It now looks like the last one did before.
        let second = stage.draw(&[&ring, &green, &red, &green], &[]);
        assert_eq!((&second[0], &second[2], &second[3]), (&first[0], &first[2], &first[3]));
        assert_ne!(second[1], first[1]);
        // The screen on the pump changes.
        let size = stage.face_size(0).expect("there is a pump");
        let (white, black) = (vec![255; (size * size * 4) as usize], [0, 0, 0, 255].repeat((size * size) as usize));
        let on_screen = |pixels, version| [(0, Face { pixels, size, version })];
        let third = stage.draw(&[&ring, &green, &red, &green], &on_screen(&white, 1));
        assert_ne!(third[0], second[0]);
        assert_eq!(at(&third[0], 0.0, 0.0), Rgb::WHITE);
        // That needs no drawing, and leaves nothing of what was there before.
        stage.let_go(0);
        assert_eq!(at(&stage.draw(&[&ring, &green, &red, &green], &on_screen(&black, 2))[0], 0.0, 0.0), Rgb::BLACK);
        assert!(stage.drawings.iter().all(|d| d.art.is_none()));
        assert_eq!(pixels(&stage.draw(&[&ring, &green, &red, &green], &[])[0]), pixels(&second[0]));
        // New light does.
        assert_eq!(pixels(&stage.draw(&[&ring, &red, &red, &green], &[])[1]), pixels(&first[1]));
    }

    #[test]
    fn pictures_lie_on_whole_pixels() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.5] {
            let stage = stage(&[(Kind::Pump, 24), (Kind::Fan, 8), (Kind::Fan, 8), (Kind::Strip, 10)], scale);
            for (place, body) in stage.places().zip(&stage.bodies) {
                let drawing = &stage.drawings[body.drawing];
                let size = ((place.width * scale).round() as usize, (place.height * scale).round() as usize);
                assert_eq!(size, (drawing.width, drawing.height));
                for value in [place.x * scale, place.y * scale] {
                    assert!((value - value.round()).abs() < 0.01, "{value} at {scale}");
                }
            }
        }
    }

    #[test]
    fn odd_numbers_do_no_harm() {
        let mut nothing = Stage::new(&[], 1.0);
        assert!(nothing.face_size(0).is_none() && nothing.draw(&[&[RED]], &[]).is_empty());
        // Fewer colours than LEDs, more colours than LEDs, no LEDs at all, and parts far too small.
        let mut stage = stage(&[(Kind::Pump, 24), (Kind::Fan, 0), (Kind::Strip, 3), (Kind::Dot, 2)], 1.5);
        assert_eq!(stage.draw(&[&[Rgb::WHITE; 5], &[Rgb::WHITE; 9]], &[]).len(), 4);
        let place = Place { x: 0.0, y: 0.0, width: 1.0, height: 0.0 };
        let field = Kind::Field { across: 1, down: 60_000 };
        let keys = [Key { x: 60_000, y: 0, width: 60_000, height: 1 }];
        let part = |kind, leds, keys| Part { kind, place, leds, keys };
        let parts = [part(Kind::Pump, 24, &[][..]), part(Kind::Fan, 8, &[]), part(Kind::Strip, 10, &[]), part(field, 3, &keys)];
        let mut tiny = Stage::new(&parts, 1.0);
        let face = Face { pixels: &[0; 4], size: 1, version: 1 };
        tiny.draw(&[&[Rgb::WHITE; 24], &[Rgb::WHITE; 8], &[Rgb::WHITE; 10], &[Rgb::WHITE; 3]], &[(0, face)]);
        ring(&[], 20);
        ring(&[RED], 0);
    }
}
