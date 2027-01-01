// SPDX-License-Identifier: GPL-3.0-or-later
//! Draws a pump, a fan, a strip of light, a single light and a keyboard from the front, made of distances to shapes, so that every size and
//! scale is sharp.
//!
//! What never changes is drawn once. Light is then only added to it, the way real light is, and turned into colours of the screen at the
//! very end: each lit pixel knows which two LEDs reach it and how much of them.

use std::{f32::consts::TAU, sync::LazyLock};

use nocue_core::{color::Rgb, device::Place as Key};
use nocue_window::{Image, Rgba8Pixel, SharedPixelBuffer};

use super::{Face, Kind};

type Light = [f32; 3];

/// How much of the width of a pump its screen takes.
pub const SCREEN: f32 = 0.70;
const BLADES: f32 = 9.0;

/// From a byte of a colour to light.
static TO_LIGHT: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let v = i as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    })
});

/// The way back, in steps of 1/4096. Light that is too bright bleaches a little instead of being cut off.
static TO_SCREEN: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let soft = |v: f32| if v < 0.7 { v } else { 0.7 + 0.3 * (1.0 - (-(v - 0.7) / 0.3).exp()) };
    let curve = |v: f32| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (0..STEPS).map(|i| (curve(soft(i as f32 / 4096.0)) * 255.0 + 0.5) as u8).collect()
});
const STEPS: usize = 2 * 4096;

fn light(color: Rgb) -> Light {
    [color.r, color.g, color.b].map(|v| TO_LIGHT[usize::from(v)])
}

fn grey(code: u32) -> Light {
    let [_, r, g, b] = code.to_be_bytes();
    light(Rgb::new(r, g, b))
}

/// Grey plastic and metal, which look right in the dark and in the light.
struct Matter {
    shell_top: Light,
    shell_bottom: Light,
    rim: Light,
    well: Light,
    blade: Light,
    hub: Light,
    /// Frosted plastic in front of an LED that is off.
    diffuser: Light,
}

static MATTER: LazyLock<Matter> = LazyLock::new(|| Matter {
    shell_top: grey(0x33363B),
    shell_bottom: grey(0x1E2023),
    rim: grey(0x6A6F77),
    well: grey(0x07080A),
    blade: grey(0x34373D),
    hub: grey(0x2B2E33),
    diffuser: grey(0x34373D),
});

fn mix(under: &mut Light, over: Light, part: f32) {
    for (under, over) in under.iter_mut().zip(over) {
        *under += (over - *under) * part;
    }
}

fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much of a pixel a shape covers when the middle of the pixel is this far outside of it.
fn cover(outside: f32) -> f32 {
    (0.5 - outside).clamp(0.0, 1.0)
}

/// How far outside of a box with round corners a point is. Below 0 when it is inside.
fn box_distance(x: f32, y: f32, half: (f32, f32), corner: f32) -> f32 {
    let (dx, dy) = (x.abs() - half.0 + corner, y.abs() - half.1 + corner);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - corner
}

/// A pixel that light reaches: what it is without any, and how much of which two LEDs is added.
struct Beam {
    pixel: u32,
    first: u16,
    second: u16,
    between: f32,
    strength: f32,
    /// Of all LEDs together.
    of_all: f32,
    still: Light,
    /// How much of what is behind it can't be seen. `None` for light in the air, which covers as much as it is bright.
    cover: Option<f32>,
}

/// One drawing. Parts of the same kind and size share it.
pub struct Art {
    width: usize,
    height: usize,
    leds: usize,
    /// The picture with everything dark.
    dark: Vec<Rgba8Pixel>,
    beams: Vec<Beam>,
}

/// What a drawing says about one pixel.
struct Spot {
    still: Light,
    cover: Option<f32>,
    /// Where its light comes from: a place along the LEDs from 0 to 1, whether they are closed to a ring, and how much of it arrives.
    along: f32,
    is_ring: bool,
    strength: f32,
    of_all: f32,
}

impl Spot {
    fn dark(still: Light, cover: f32) -> Self {
        Self { still, cover: Some(cover), along: 0.0, is_ring: false, strength: 0.0, of_all: 0.0 }
    }
}

impl Art {
    /// `width` and `height` are pixels of the screen, and `scale` how many of them a logical one has.
    pub fn new(kind: Kind, width: usize, height: usize, leds: usize, keys: &[Key], scale: f32) -> Self {
        let mut art = Self { width, height, leds, dark: Vec::with_capacity(width * height), beams: Vec::new() };
        let half = (width as f32 / 2.0, height as f32 / 2.0);
        for py in 0..height {
            for px in 0..width {
                let (x, y) = (px as f32 + 0.5 - half.0, py as f32 + 0.5 - half.1);
                let spot = match kind {
                    Kind::Pump => pump(x / half.0, y / half.0, half.0),
                    Kind::Fan => fan(x / half.0, y / half.0, half.0),
                    Kind::Strip => strip(x, y, half, scale),
                    Kind::Dot => dot(x / half.0, y / half.0, half.0),
                    Kind::Field { .. } => Spot::dark(plate(x, y, half, scale), cover(box_distance(x, y, half, 7.0 * scale) + 0.5)),
                };
                art.add(spot);
            }
        }
        if let Kind::Field { across, down } = kind {
            art.add_keys(keys, (f32::from(across), f32::from(down)), scale);
        }
        art
    }

    fn add(&mut self, spot: Spot) {
        let pixel = self.dark.len() as u32;
        self.dark.push(to_pixel(spot.still, Some(spot.cover.unwrap_or(0.0))));
        if self.leds == 0 || spot.strength + spot.of_all < 0.002 {
            return;
        }
        let count = self.leds as f32;
        let (first, second, between) = if spot.is_ring {
            let place = spot.along.rem_euclid(1.0) * count;
            let first = place as usize % self.leds;
            (first, (first + 1) % self.leds, place.fract())
        } else {
            let place = (spot.along * count - 0.5).clamp(0.0, count - 1.0);
            (place as usize, (place as usize + 1).min(self.leds - 1), place.fract())
        };
        let (first, second) = (first as u16, second as u16);
        self.beams.push(Beam {
            pixel,
            first,
            second,
            between,
            strength: spot.strength,
            of_all: spot.of_all,
            still: spot.still,
            cover: spot.cover,
        });
    }

    /// The keys lie on the plate, which is there already. Each has an LED of its own.
    fn add_keys(&mut self, keys: &[Key], (across, down): (f32, f32), scale: f32) {
        let half = (self.width as f32 / 2.0, self.height as f32 / 2.0);
        let edge = (7.0 * scale).min(half.1 * 0.07);
        let size = ((2.0 * (half.0 - edge)) / across).min((2.0 * (half.1 - edge)) / down).max(0.0);
        let left = half.0 - across * size / 2.0;
        let top = half.1 - down * size / 2.0;
        let under = MATTER.well;
        for (led, key) in keys.iter().take(self.leds).enumerate() {
            let key_half = (f32::from(key.width) * size / 2.0, f32::from(key.height) * size / 2.0);
            let middle = (left + f32::from(key.x) * size + key_half.0, top + f32::from(key.y) * size + key_half.1);
            let cap = ((key_half.0 - 7.0 * size).max(0.5), (key_half.1 - 7.0 * size).max(0.5));
            let corner = (18.0 * size).min(cap.0).min(cap.1);
            let span =
                |middle: f32, half: f32, most: usize| (middle - half).max(0.0) as usize..((middle + half).max(0.0) as usize + 1).min(most);
            for py in span(middle.1, cap.1, self.height) {
                for px in span(middle.0, cap.0, self.width) {
                    let (x, y) = (px as f32 + 0.5 - middle.0, py as f32 + 0.5 - middle.1);
                    let part = cover(box_distance(x, y, cap, corner));
                    if part <= 0.0 {
                        continue;
                    }
                    let mut still = under;
                    // Lighter at the top, as if light fell on it.
                    mix(&mut still, MATTER.blade.map(|v| v * (1.1 - 0.35 * (y / cap.1 + 1.0) / 2.0)), part);
                    let pixel = py * self.width + px;
                    self.dark[pixel] = to_pixel(still, Some(1.0));
                    let strength = part * (0.95 - 0.30 * (x / cap.0).hypot(y / cap.1).min(1.0));
                    let (first, pixel) = (led as u16, pixel as u32);
                    self.beams.push(Beam { pixel, first, second: first, between: 0.0, strength, of_all: 0.0, still, cover: Some(1.0) });
                }
            }
        }
    }

    /// One picture. Colours that are missing are dark.
    pub fn draw(&self, leds: &[Rgb]) -> SharedPixelBuffer<Rgba8Pixel> {
        let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(self.width as u32, self.height as u32);
        let frame = buffer.make_mut_slice();
        frame.copy_from_slice(&self.dark);
        let leds: Vec<Light> = (0..self.leds).map(|i| leds.get(i).map_or([0.0; 3], |led| light(*led))).collect();
        if leds.iter().flatten().any(|v| *v > 0.0) {
            let mut all = [0.0; 3];
            for led in &leds {
                mix_in(&mut all, *led, 1.0 / leds.len() as f32);
            }
            for beam in &self.beams {
                let (first, second) = (leds[usize::from(beam.first)], leds[usize::from(beam.second)]);
                let lit: Light = std::array::from_fn(|i| {
                    beam.still[i] + (first[i] + (second[i] - first[i]) * beam.between) * beam.strength + all[i] * beam.of_all
                });
                frame[beam.pixel as usize] = to_pixel(lit, beam.cover);
            }
        }
        buffer
    }
}

/// Puts what is on its screen into the middle of a pump. Pixel by pixel, because scaling would blur the figures.
pub fn show_face(pump: &mut SharedPixelBuffer<Rgba8Pixel>, face: &Face<'_>) {
    let (size, width, height) = (face.size as usize, pump.width() as usize, pump.height() as usize);
    if size == 0 || size > width.min(height) {
        return;
    }
    let (left, top) = ((width - size) / 2, (height - size) / 2);
    for (row, line) in face.pixels.chunks_exact(size * 4).zip(pump.make_mut_slice().chunks_exact_mut(width).skip(top)) {
        for (pixel, source) in line[left..].iter_mut().zip(row.as_chunks::<4>().0) {
            let through = 255 - u32::from(source[3]);
            let over = |under: u8, over: u8| ((u32::from(under) * through + 127) / 255 + u32::from(over)).min(255) as u8;
            *pixel = Rgba8Pixel::new(over(pixel.r, source[0]), over(pixel.g, source[1]), over(pixel.b, source[2]), pixel.a);
        }
    }
}

fn mix_in(to: &mut Light, light: Light, part: f32) {
    for (to, light) in to.iter_mut().zip(light) {
        *to += light * part;
    }
}

/// Premultiplied for blending the layers before upload to GPUI.
fn to_pixel(light: Light, cover: Option<f32>) -> Rgba8Pixel {
    let [r, g, b] = light.map(|v| TO_SCREEN[((v.max(0.0) * 4096.0) as usize).min(STEPS - 1)]);
    match cover {
        Some(1.0) => Rgba8Pixel::new(r, g, b, 255),
        Some(cover) => {
            let thin = |v: u8| (f32::from(v) * cover + 0.5) as u8;
            Rgba8Pixel::new(thin(r), thin(g), thin(b), (cover * 255.0 + 0.5) as u8)
        }
        None => Rgba8Pixel::new(r, g, b, r.max(g).max(b)),
    }
}

/// The turn from the top, clockwise.
fn turn(x: f32, y: f32) -> f32 {
    (x.atan2(-y) / TAU).rem_euclid(1.0)
}

/// `x` and `y` go from -1 to 1. `half` is how many pixels 1 is.
fn pump(x: f32, y: f32, half: f32) -> Spot {
    let m = &*MATTER;
    let (r, turn, px) = (x.hypot(y), turn(x, y), 1.0 / half);
    let on = |outside: f32| cover(outside * half);
    let line = |outside: f32, width: f32| on(outside.abs() - width / 2.0);
    let body = r - 1.0 + px * 0.5;
    // Turned metal: brighter where the light from above runs along the grooves.
    let mut still = m.shell_top;
    mix(&mut still, m.shell_bottom, smooth(-1.0, 1.0, y));
    let sheen = (turn * TAU * 2.0 - 0.5).cos().max(0.0).powi(3) * 0.35 + ((turn + 0.31) * TAU * 3.0).cos().max(0.0).powi(6) * 0.12;
    still = still.map(|v| v * (0.86 + sheen));
    mix(&mut still, m.rim, line(body + px * 0.8, px * 1.6) * (0.75 - 0.5 * smooth(-0.9, 0.6, y)));
    // The ring of light in a groove of its own, and what it throws on the metal beside it.
    let groove = (r - 0.855).abs() - 0.052;
    mix(&mut still, m.well, on(groove - 0.012));
    let guide = on(groove);
    mix(&mut still, m.diffuser, guide * 0.8);
    let core = 1.0 - ((r - 0.855).abs() / 0.052).min(1.0).powi(2) * 0.42;
    let mut strength = guide * 1.15 * core + 0.30 * (-groove.max(0.0) / 0.045).exp() * (1.0 - guide);
    // Black glass, with the screen under it.
    let glass = on(r - 0.765);
    mix(&mut still, [0.0012, 0.0013, 0.0016], glass);
    mix(&mut still, m.rim, line(r - 0.765, px * 1.4) * 0.42);
    strength *= 1.0 - glass;
    // Without a screen it is a cap, which can be seen as long as nothing is shown on it.
    let cap = cover((r - 0.60) * half);
    let brushed = 0.80 + 0.30 * ((turn + 0.06) * TAU * 2.0).cos().max(0.0).powi(4) - 0.16 * y;
    mix(&mut still, m.shell_bottom.map(|v| v * brushed), cap);
    mix(&mut still, m.rim, line(r - 0.60, px * 1.3) * (0.42 - 0.24 * smooth(-0.6, 0.4, y)));
    Spot { still, cover: Some(on(body)), along: turn, is_ring: true, strength, of_all: 0.0 }
}

fn fan(x: f32, y: f32, half: f32) -> Spot {
    let m = &*MATTER;
    let (r, turn, px) = (x.hypot(y), turn(x, y), 1.0 / half);
    let on = |outside: f32| cover(outside * half);
    let line = |outside: f32, width: f32| on(outside.abs() - width / 2.0);
    // The frame, lit from above, with a screw in each corner.
    let body = box_distance(x, y, (1.0 - px * 0.5, 1.0 - px * 0.5), 0.17);
    let mut still = m.shell_top;
    mix(&mut still, m.shell_bottom, smooth(-1.0, 1.0, y));
    mix(&mut still, m.rim, line(body + px * 0.6, px * 1.2) * (0.55 - 0.4 * smooth(-1.0, 0.4, y)));
    let screw = (x.abs() - 0.835).hypot(y.abs() - 0.835) - 0.068;
    mix(&mut still, m.well, on(screw) * 0.9);
    mix(&mut still, m.rim, line(screw, px * 1.1) * 0.32);
    // The opening, with a light guide around it.
    mix(&mut still, m.well, on(r - 0.925));
    mix(&mut still, m.rim, line(r - 0.925, px * 1.1) * 0.3);
    let guide = on((r - 0.872).abs() - 0.034);
    mix(&mut still, m.diffuser, guide * 0.85);
    let core = 1.0 - ((r - 0.872).abs() / 0.034).min(1.0).powi(2) * 0.45;
    let mut strength = guide * 1.12 * core;
    let mut of_all = 0.0;
    // Blades: swept back, wider towards the outside, and rounded at the tip.
    let out = ((r - 0.26) / 0.56).clamp(0.0, 1.0);
    if r < 0.835 {
        let sweep = 0.035 + 0.155 * out.powf(1.35);
        let local = ((turn - 0.031 - sweep) * BLADES).rem_euclid(1.0);
        let wide = 0.60 + 0.20 * smooth(0.0, 0.8, out);
        let from_edges = local.min(wide - local) * r * TAU / BLADES;
        let tip = 0.818 - r - 0.14 * (local / wide - 0.5).powi(2);
        let blade = cover(-from_edges * half) * cover(-tip * half);
        let across = (local / wide).clamp(0.0, 1.0);
        // The leading edge catches the light, and the blade turns away from there.
        let relief = (0.42 + 0.75 * (1.0 - across).powf(1.6)) * (0.72 + 0.38 * (-(y / r.max(0.05))).clamp(-1.0, 1.0));
        mix(&mut still, m.blade.map(|v| v * relief), blade);
        // Clear plastic carries the light in from the rim, and it fades on the way.
        let reach = (0.10 + 0.62 * smooth(0.18, 0.9, out)) * (0.30 + 0.80 * (1.0 - across).powf(1.2));
        let shared = 0.25 * (1.0 - out);
        strength = strength * (1.0 - blade) + blade * reach * (1.0 - shared) + (1.0 - blade) * 0.045 * out;
        of_all = blade * reach * shared;
    }
    // The hub.
    let hub = on(r - 0.285);
    let sheen = 0.78 + 0.34 * ((turn - 0.06) * TAU * 2.0).cos().max(0.0).powi(2) * smooth(0.02, 0.26, r) - 0.12 * y / 0.285;
    mix(&mut still, m.hub.map(|v| v * sheen), hub);
    mix(&mut still, m.rim, line(r - 0.285 + px * 0.5, px * 1.2) * 0.45);
    mix(&mut still, m.well, line(r - 0.215, px * 1.2) * 0.55);
    strength = strength * (1.0 - hub) + line(r - 0.285 - px, px * 2.0) * 0.18;
    of_all *= 1.0 - hub;
    Spot { still, cover: Some(on(body)), along: turn, is_ring: true, strength, of_all }
}

/// A memory module or a strip of LEDs, standing. In pixels, because it isn't square.
fn strip(x: f32, y: f32, half: (f32, f32), scale: f32) -> Spot {
    let m = &*MATTER;
    let line = |outside: f32, width: f32| cover(outside.abs() - width / 2.0);
    let body = box_distance(x, y, (half.0 - 0.5, half.1 - 0.5), half.0 * 0.34);
    let mut still = m.shell_top;
    mix(&mut still, m.shell_bottom, smooth(-1.0, 1.0, x / half.0));
    mix(&mut still, m.rim, line(body + 0.7 * scale, 1.2 * scale) * (0.6 - 0.4 * smooth(-1.0, 1.0, x / half.0)));
    let tube = (half.0 * 0.46, (half.1 - half.0 * 0.62).max(half.0 * 0.46));
    let outside = box_distance(x, y, tube, tube.0);
    mix(&mut still, m.well, cover(outside - half.0 * 0.12));
    let inside = cover(outside);
    mix(&mut still, m.diffuser, inside * 0.8);
    let core = 1.0 - (x / tube.0).powi(2).min(1.0) * 0.4;
    let strength = inside * 1.15 * core + 0.32 * (-outside.max(0.0) / (half.0 * 0.22)).exp() * (1.0 - inside);
    let along = ((y + tube.1) / (2.0 * tube.1)).clamp(0.0, 1.0);
    Spot { still, cover: Some(cover(body)), along, is_ring: false, strength, of_all: 0.0 }
}

/// A single light, such as a logo. Several in one stand side by side.
fn dot(x: f32, y: f32, half: f32) -> Spot {
    let m = &*MATTER;
    const LENS: f32 = 0.52;
    let (r, px) = (x.hypot(y), 1.0 / half);
    let along = ((x / (2.0 * LENS)) + 0.5).clamp(0.0, 1.0);
    let lens = cover((r - LENS) * half);
    if lens > 0.0 {
        let mut still = m.diffuser;
        mix(&mut still, m.rim, cover(((r - LENS).abs() - px * 0.9) * half) * 0.8);
        let strength = 1.15 - 0.45 * (r / LENS).powi(2).min(1.0);
        return Spot { still, cover: Some(lens.max(0.02)), along, is_ring: false, strength, of_all: 0.0 };
    }
    // What it throws around itself, down to nothing at the edge of the picture.
    let far = ((r - LENS) / (0.98 - LENS)).clamp(0.0, 1.0);
    Spot { still: [0.0; 3], cover: None, along, is_ring: false, strength: 0.30 * (1.0 - far).powi(2), of_all: 0.0 }
}

/// What the keys of a keyboard lie on.
fn plate(x: f32, y: f32, half: (f32, f32), scale: f32) -> Light {
    let m = &*MATTER;
    let body = box_distance(x, y, (half.0 - 0.5, half.1 - 0.5), 7.0 * scale);
    let mut still = m.well;
    mix(&mut still, m.rim, cover((body + 0.8 * scale).abs() - 0.6 * scale) * (0.6 - 0.35 * smooth(-1.0, 1.0, y / half.1)));
    still
}

/// A small ring as a sample of an effect, blended from one LED to the next. Where nothing is lit it is a grey that shows on any background.
pub fn ring(leds: &[Rgb], pixels: u32) -> Image {
    const OFF: Rgba8Pixel = Rgba8Pixel::new(60, 62, 66, 120);
    let size = pixels.max(2);
    let half = size as f32 / 2.0;
    let thick = half * 0.5;
    let lit: Vec<Light> = leds.iter().map(|led| light(*led)).collect();
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(size, size);
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % size) as f32 + 0.5 - half, (i as u32 / size) as f32 + 0.5 - half);
        let cover = cover((x.hypot(y) - (half - thick / 2.0 - 0.25)).abs() - thick / 2.0);
        if cover <= 0.0 {
            continue;
        }
        let place = turn(x, y) * lit.len() as f32;
        let led = |i: usize| lit.get(i % lit.len().max(1)).copied().unwrap_or_default();
        let mut color = led(place as usize);
        mix(&mut color, led(place as usize + 1), place.fract());
        let on = smooth(0.002, 0.03, color[0].max(color[1]).max(color[2]));
        let (lit, off) = (to_pixel(color, Some(cover)), OFF);
        let blend = |lit: u8, off: u8| (f32::from(lit) * on + f32::from(off) * cover * (1.0 - on) + 0.5) as u8;
        *pixel = Rgba8Pixel::new(blend(lit.r, off.r), blend(lit.g, off.g), blend(lit.b, off.b), blend(lit.a, off.a));
    }
    Image::from_rgba8_premultiplied(buffer)
}
