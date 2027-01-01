// SPDX-License-Identifier: GPL-3.0-or-later
// `Ink` adds up areas in the way of font-rs by Raph Levien (Apache-2.0): https://github.com/raphlinus/font-rs
//! Large figures and small words, both made to be read from a metre away.
use std::{collections::HashMap, fs};

use nocue_core::{
    color::Rgb,
    screen::{SCREEN_SIZE as SIZE, Typeface},
};
use skrifa::{
    FontRef, MetadataProvider,
    instance::Size,
    outline::{DrawSettings, OutlinePen},
};

use crate::canvas::{Canvas, Point, blend};

/// The height of a digit for a type size of 1.
pub const HEIGHT: f32 = 0.715;

/// A file, and the place on its axes if it has any.
#[cfg(not(target_os = "linux"))]
type Font = (&'static str, &'static [(&'static str, f32)]);

/// The first one that is there and has digits is used. Bahnschrift is an even typeface in the style of road signs, made to be read
/// from afar, and part of every Windows 10 and 11.
#[cfg(not(target_os = "linux"))]
const PLAIN: [Font; 5] = [
    ("bahnschrift.ttf", &[("wght", 600.0), ("wdth", 100.0)]),
    ("SegUIVar.ttf", &[("wght", 600.0), ("opsz", 36.0)]),
    ("seguisb.ttf", &[]),
    ("segoeuib.ttf", &[]),
    ("arialbd.ttf", &[]),
];
#[cfg(not(target_os = "linux"))]
const LIGHT: [Font; 3] = [
    ("bahnschrift.ttf", &[("wght", 340.0), ("wdth", 100.0)]),
    ("SegUIVar.ttf", &[("wght", 300.0), ("opsz", 36.0)]),
    ("segoeuisl.ttf", &[]),
];
#[cfg(not(target_os = "linux"))]
const NARROW: [Font; 2] = [("bahnschrift.ttf", &[("wght", 600.0), ("wdth", 75.0)]), ("ARIALNB.TTF", &[])];
/// Windows 11 has the first one, and every Windows the second.
#[cfg(not(target_os = "linux"))]
const MONO: [Font; 3] = [("CascadiaMono.ttf", &[("wght", 600.0)]), ("consolab.ttf", &[]), ("courbd.ttf", &[])];

/// Each typeface is read when it is first needed.
#[derive(Default)]
pub struct Typefaces(#[cfg(windows)] [std::cell::OnceCell<Letters>; 4]);

impl Typefaces {
    pub fn get(&self, typeface: Typeface) -> &Letters {
        let place = match typeface {
            Typeface::Plain => 0,
            Typeface::Light => 1,
            Typeface::Narrow => 2,
            Typeface::Mono => 3,
        };
        #[cfg(target_os = "linux")]
        static FACES: [std::sync::OnceLock<Letters>; 4] = [const { std::sync::OnceLock::new() }; 4];
        #[cfg(target_os = "linux")]
        let faces = &FACES;
        #[cfg(windows)]
        let faces = &self.0;
        faces[place].get_or_init(|| Letters::load(typeface))
    }
}

/// The outlines of all characters a face may need, read once. What the font lacks is left out of texts.
#[derive(Default)]
pub struct Letters {
    glyphs: HashMap<char, Glyph>,
    /// The room every digit gets, so that a number does not wobble while it counts.
    digit: f32,
    /// How high a digit is for a type size of 1.
    pub cap: f32,
    /// How thick the lines are, compared with the plain typeface. For the signs that are drawn by hand.
    weight: f32,
    /// Every character takes the same room.
    is_mono: bool,
}

/// For a type size of 1, standing on y = 0 and reaching up into negative y.
struct Glyph {
    advance: f32,
    curves: Vec<[Point; 3]>,
}

impl Letters {
    pub fn load(typeface: Typeface) -> Self {
        #[cfg(target_os = "linux")]
        let letters = {
            // The weights are those of Bahnschrift. A family that is a single variable file would come in its usual weight without them.
            let (pattern, axes): (_, &[_]) = match typeface {
                Typeface::Plain => ("sans-serif:bold", &[("wght", 600.0)]),
                Typeface::Light => ("sans-serif:light", &[("wght", 340.0)]),
                Typeface::Narrow => ("sans-serif:condensed:bold", &[("wght", 600.0), ("wdth", 75.0)]),
                Typeface::Mono => ("monospace:bold", &[("wght", 600.0)]),
            };
            // Resolve the desktop's family once per face, outside the frame loop.
            let answer = std::process::Command::new("fc-match")
                .args(["-f", "%{index} %{file}", pattern])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8(o.stdout).ok());
            let usual = ["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/noto/NotoSans-Regular.ttf"];
            let mut face = answer
                .as_deref()
                .and_then(file_and_place)
                .into_iter()
                .chain(usual.map(|file| (file, 0)))
                .find_map(|(file, place)| Self::read_one(&fs::read(file).ok()?, place, axes))
                .unwrap_or_default();
            // Keep the clock and figures inside the circular display regardless of
            // the desktop font. Preserve the different widths of the editor faces.
            if face.cap > 0.0 && face.digit > 0.0615 {
                let digit = match typeface {
                    Typeface::Narrow => 0.43,
                    Typeface::Light => 0.51,
                    Typeface::Plain => 0.53,
                    Typeface::Mono => 0.60,
                };
                let sx = (digit - 0.0615) / (face.digit - 0.0615);
                for glyph in face.glyphs.values_mut() {
                    glyph.advance *= sx;
                    for point in glyph.curves.iter_mut().flatten() {
                        point[0] *= sx;
                        point[1] *= HEIGHT / face.cap;
                    }
                }
                face.cap = HEIGHT;
                face.digit = digit;
            }
            face
        };
        #[cfg(not(target_os = "linux"))]
        let letters = {
            let folder = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
            let fonts: &[Font] = match typeface {
                Typeface::Plain => &[],
                Typeface::Light => &LIGHT,
                Typeface::Narrow => &NARROW,
                Typeface::Mono => &MONO,
            };
            let read = |(file, axes): &Font| Self::read(&fs::read(folder.join(file)).ok()?, axes);
            fonts.iter().chain(&PLAIN).find_map(read).unwrap_or_default()
        };
        let weight = if typeface == Typeface::Light { 0.62 } else { 1.0 };
        Self { weight, is_mono: typeface == Typeface::Mono, ..letters }
    }

    /// `None` when there is something wrong with the font.
    #[cfg(not(target_os = "linux"))]
    fn read(file: &[u8], axes: &[(&str, f32)]) -> Option<Self> {
        Self::read_font(&FontRef::new(file).ok()?, axes)
    }

    /// The same for a file that may hold several fonts.
    #[cfg(target_os = "linux")]
    pub fn read_one(file: &[u8], number: u32, axes: &[(&str, f32)]) -> Option<Self> {
        Self::read_font(&FontRef::from_index(file, number).ok()?, axes)
    }

    fn read_font(font: &FontRef, axes: &[(&str, f32)]) -> Option<Self> {
        let place = font.axes().location(axes.iter().copied());
        let (charmap, outlines) = (font.charmap(), font.outline_glyphs());
        let metrics = font.glyph_metrics(Size::unscaled(), &place);
        let unit = 1.0 / f32::from(font.metrics(Size::unscaled(), &place).units_per_em.max(1));
        // Texts are in capitals. The colon, the minus and the degree sign are drawn by hand.
        let needed = (' '..='\u{17F}').chain(['–', '—', '’', '…']).filter(|c| !c.is_lowercase() && !c.is_control());
        let glyphs = needed.filter_map(|c| {
            let id = charmap.map(c)?;
            let mut pen = Pen { unit, ..Pen::default() };
            outlines.get(id)?.draw(DrawSettings::unhinted(Size::unscaled(), &place), &mut pen).ok()?;
            Some((c, Glyph { advance: metrics.advance_width(id)? * unit, curves: pen.curves }))
        });
        let glyphs: HashMap<_, _> = glyphs.collect();
        let (mut widest, mut cap) = (0.0f32, 0.0f32);
        for c in '0'..='9' {
            let across = glyphs.get(&c)?.curves.iter().flatten().map(|p| p[0]);
            let (left, right) = across.fold((f32::MAX, f32::MIN), |(low, high), x| (low.min(x), high.max(x)));
            widest = widest.max(right - left);
        }
        for point in glyphs.get(&'1')?.curves.iter().flatten() {
            cap = cap.max(-point[1]);
        }
        Some(Self { glyphs, digit: widest + 0.0615, cap: cap.max(0.1), weight: 1.0, is_mono: false })
    }

    fn cell(&self, c: char) -> f32 {
        match c {
            _ if self.is_mono => self.glyphs.get(&c).or_else(|| self.glyphs.get(&'0')).map_or(0.6, |glyph| glyph.advance),
            '0'..='9' => self.digit,
            'A'..='Z' => self.glyphs.get(&c).map_or(0.0, |glyph| glyph.advance + 0.02),
            '−' => 0.45,
            _ => 0.27,
        }
    }

    /// For a type size of 1.
    pub fn width(&self, figures: &str) -> f32 {
        figures.chars().map(|c| self.cell(c)).sum()
    }

    /// Centred on a point.
    pub fn figures(&self, canvas: &mut Canvas, text: &str, [x, y]: Point, size: f32, color: Rgb) {
        let mut left = x - self.width(text) * size / 2.0;
        let mut ink = Ink::default();
        for c in text.chars() {
            let cell = self.cell(c) * size;
            let middle = left + cell / 2.0;
            match (c, self.glyphs.get(&c)) {
                // Halfway up the digits, not on the line they stand on.
                (':', _) => {
                    canvas.disc([middle, y - size * 0.15], size * 0.062, color);
                    canvas.disc([middle, y + size * 0.15], size * 0.062, color);
                }
                ('−', _) => canvas.bar([middle, y], cell * 0.76, size * 0.1, color),
                (_, Some(glyph)) => ink.add(glyph, [middle - glyph.advance * size / 2.0, y + HEIGHT * size / 2.0], size),
                _ => {}
            }
            left += cell;
        }
        ink.paint(canvas, color);
    }

    /// A small unit: % or W.
    pub fn unit(&self, canvas: &mut Canvas, text: &str, [mut left, baseline]: Point, size: f32, color: Rgb) {
        let mut ink = Ink::default();
        for glyph in text.chars().filter_map(|c| self.glyphs.get(&c)) {
            ink.add(glyph, [left, baseline], size);
            left += glyph.advance * size;
        }
        ink.paint(canvas, color);
    }

    /// Spaced capitals, centred. They shrink a little to fit the room and are then cut.
    pub fn words(&self, canvas: &mut Canvas, text: &str, [x, baseline]: Point, size: f32, room: f32, color: Rgb) {
        if let Some(words) = self.fit(text, size, room) {
            let mut ink = Ink::default();
            words.write(&mut ink, [x - words.width() / 2.0, baseline]);
            ink.paint(canvas, color);
        }
    }

    /// `None` when there is nothing to write.
    pub fn fit(&self, text: &str, size: f32, room: f32) -> Option<Fitted<'_>> {
        const SMALLEST: f32 = 0.8;
        let mut glyphs: Vec<&Glyph> = text.trim().to_uppercase().chars().filter_map(|c| self.glyphs.get(&c)).collect();
        let width = |glyphs: &[&Glyph]| glyphs.iter().map(|g| g.advance + SPACE).sum::<f32>() - SPACE;
        let mut wide = width(&glyphs);
        if let (Some(dots), true) = (self.glyphs.get(&'…'), wide * size * SMALLEST > room) {
            while (wide + SPACE + dots.advance) * size * SMALLEST > room && glyphs.len() > 1 {
                wide -= glyphs.pop().map_or(0.0, |g| g.advance + SPACE);
            }
            while glyphs.len() > 1 && glyphs.last().is_some_and(|g| g.curves.is_empty()) {
                glyphs.pop();
            }
            glyphs.push(dots);
            wide = width(&glyphs);
        }
        (!glyphs.is_empty()).then(|| Fitted { glyphs, wide, size: size.min(room / wide) })
    }

    /// The outlines of figures whose left end and middle line are given. For what is stamped, the signs drawn by hand are outlines too.
    pub fn write_figures(&self, ink: &mut Ink, text: &str, [mut left, y]: Point, size: f32) {
        for c in text.chars() {
            let cell = self.cell(c) * size;
            let middle = left + cell / 2.0;
            match (c, self.glyphs.get(&c)) {
                (':', _) if !self.is_mono => {
                    for side in [-1.0, 1.0] {
                        ink.disc([middle, y + side * self.cap * size * 0.21], size * 0.062 * self.weight.max(0.85));
                    }
                }
                ('−', _) => ink.bar([middle, y], cell * 0.76, size * 0.1 * self.weight),
                (_, Some(glyph)) => ink.add(glyph, [middle - glyph.advance * size / 2.0, y + self.cap * size / 2.0], size),
                _ => {}
            }
            left += cell;
        }
    }

    /// The degree sign. Its ring is as high as the top of a digit.
    pub fn write_degree(&self, ink: &mut Ink, [left, y]: Point, size: f32) {
        let top = y - self.cap * size / 2.0;
        ink.ring([left + size * 0.1, top + size * 0.095], size * 0.072, size * 0.047 * self.weight);
    }

    #[cfg(test)]
    pub fn has(&self, c: char) -> bool {
        self.glyphs.contains_key(&c)
    }

    #[cfg(all(test, windows))]
    pub fn read_only(file: &str, axes: &[(&str, f32)]) -> Option<Self> {
        Self::read(&fs::read(std::path::PathBuf::from(r"C:\Windows\Fonts").join(file)).ok()?, axes)
    }
}

/// What `fc-match` has answered: a file, and which of its fonts. The upper half of that number is for a variable one and names a style.
#[cfg(target_os = "linux")]
pub fn file_and_place(answer: &str) -> Option<(&str, u32)> {
    let (number, file) = answer.split_once(' ')?;
    Some((file, number.parse::<u32>().ok()? & 0xFFFF))
}

const SPACE: f32 = 0.06;

/// Capitals that are as large as their room allows.
pub struct Fitted<'a> {
    glyphs: Vec<&'a Glyph>,
    /// For a type size of 1.
    wide: f32,
    size: f32,
}

impl Fitted<'_> {
    pub fn width(&self) -> f32 {
        self.wide * self.size
    }

    pub fn write(&self, ink: &mut Ink, [mut left, baseline]: Point) {
        for glyph in &self.glyphs {
            ink.add(glyph, [left, baseline], self.size);
            left += (glyph.advance + SPACE) * self.size;
        }
    }
}

/// Collects an outline. Straight lines are kept as curves whose middle point is half way.
#[derive(Default)]
struct Pen {
    unit: f32,
    start: Point,
    at: Point,
    curves: Vec<[Point; 3]>,
}

impl Pen {
    fn curve(&mut self, by: Point, to: Point) {
        self.curves.push([self.at, by, to]);
        self.at = to;
    }
    fn place(&self, x: f32, y: f32) -> Point {
        [x * self.unit, -y * self.unit]
    }
    fn straight(&mut self, to: Point) {
        if to != self.at {
            self.curve([(self.at[0] + to[0]) / 2.0, (self.at[1] + to[1]) / 2.0], to);
        }
    }
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.place(x, y);
        self.at = self.start;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.straight(self.place(x, y));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.curve(self.place(cx, cy), self.place(x, y));
    }
    /// Not in any of our fonts. One simpler curve is close enough.
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (a, b, to) = (self.place(ax, ay), self.place(bx, by), self.place(x, y));
        let middle = |i: usize| (3.0 * (a[i] + b[i]) - self.at[i] - to[i]) / 4.0;
        self.curve([middle(0), middle(1)], to);
    }
    fn close(&mut self) {
        self.straight(self.start);
    }
}

/// Shapes about to be painted in one colour, as straight lines on the canvas.
#[derive(Default)]
pub struct Ink(Vec<[Point; 2]>);

/// How much of each pixel in a piece of the canvas something covers.
pub struct Cover {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub values: Vec<f32>,
}

impl Ink {
    pub fn disc(&mut self, middle: Point, radius: f32) {
        self.circle(middle, radius, 1.0);
    }

    pub fn ring(&mut self, middle: Point, radius: f32, width: f32) {
        self.circle(middle, radius + width / 2.0, 1.0);
        // The other way round, so that it is taken away.
        self.circle(middle, radius - width / 2.0, -1.0);
    }

    fn circle(&mut self, middle: Point, radius: f32, way: f32) {
        const CORNERS: u32 = 48;
        let at = |i: u32| {
            let (sin, cos) = (way * std::f32::consts::TAU * i as f32 / CORNERS as f32).sin_cos();
            [middle[0] + radius * cos, middle[1] + radius * sin]
        };
        self.0.extend((0..CORNERS).map(|i| [at(i), at((i + 1) % CORNERS)]));
    }

    pub fn bar(&mut self, middle: Point, width: f32, height: f32) {
        let at = |x: f32, y: f32| [middle[0] + x * width / 2.0, middle[1] + y * height / 2.0];
        let corners = [at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0)];
        self.0.extend((0..4).map(|i| [corners[i], corners[(i + 1) % 4]]));
    }

    fn add(&mut self, glyph: &Glyph, [x, y]: Point, size: f32) {
        for curve in &glyph.curves {
            let [a, b, c] = curve.map(|p| [x + p[0] * size, y + p[1] * size]);
            // Enough straight pieces to stay within a 30th of a pixel of the curve.
            let bend = (a[0] - 2.0 * b[0] + c[0]).abs().max((a[1] - 2.0 * b[1] + c[1]).abs());
            let pieces = (bend * 4.0).sqrt().ceil().clamp(1.0, 32.0);
            let mut from = a;
            for i in 1..=pieces as u32 {
                let t = i as f32 / pieces;
                let at = |i: usize| (1.0 - t) * ((1.0 - t) * a[i] + 2.0 * t * b[i]) + t * t * c[i];
                let to = [at(0), at(1)];
                self.0.push([from, to]);
                from = to;
            }
        }
    }

    /// Works out how much of each pixel is covered, exactly. In each row, every line changes what is covered from its own place to
    /// the right end, so only the change is noted, and added up from left to right at the end. What is left or right of the picture
    /// is pushed to its edge. `None` when there is nothing.
    pub fn cover(self) -> Option<Cover> {
        let size = SIZE as f32;
        let points = || self.0.iter().flatten().filter(|p| p[0].is_finite() && p[1].is_finite());
        let (mut low, mut high) = ([size; 2], [0.0f32; 2]);
        for p in points() {
            for i in 0..2 {
                low[i] = low[i].min(p[i].max(0.0));
                high[i] = high[i].max(p[i].min(size));
            }
        }
        if low[0] >= high[0] || low[1] >= high[1] {
            return None;
        }
        let (left, top) = (low[0] as usize, low[1] as usize);
        let (width, height) = (high[0].ceil() as usize - left, high[1].ceil() as usize - top);
        let stride = width + 2;
        let mut change = vec![0.0f32; stride * height];
        for &[from, to] in &self.0 {
            let shift = |p: Point| [(p[0] - left as f32).clamp(0.0, width as f32), p[1] - top as f32];
            note(&mut change, stride, shift(from), shift(to));
        }
        let mut values = Vec::with_capacity(width * height);
        for row in change.chunks_exact(stride) {
            let mut sum = 0.0;
            values.extend(row[..width].iter().map(|change| {
                sum += change;
                sum.abs()
            }));
        }
        Some(Cover { left, top, width, values })
    }

    fn paint(self, canvas: &mut Canvas, color: Rgb) {
        if let Some(cover) = self.cover() {
            cover.paint(canvas, color, 1.0);
        }
    }
}

impl Cover {
    pub fn paint(&self, canvas: &mut Canvas, color: Rgb, strength: f32) {
        for (y, row) in self.values.chunks_exact(self.width).enumerate() {
            let start = (self.top + y) * SIZE + self.left;
            for (pixel, cover) in canvas.pixels[start..start + self.width].iter_mut().zip(row) {
                if *cover > 1.0 / 512.0 {
                    blend(pixel, color, cover * strength);
                }
            }
        }
    }

    /// Blurred by a bell curve that is this wide, and larger by as much as it takes.
    pub fn blurred(&self, sigma: f32) -> Self {
        // Three times the average of a row of pixels is as good as a bell.
        let reach = (((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0).round().max(1.0) as usize;
        let margin = 3 * reach;
        let height = self.values.len() / self.width;
        let (left, top) = (self.left.saturating_sub(margin), self.top.saturating_sub(margin));
        let (right, bottom) = ((self.left + self.width + margin).min(SIZE), (self.top + height + margin).min(SIZE));
        let (width, height) = (right - left, bottom - top);
        let mut values = vec![0.0; width * height];
        for (y, row) in self.values.chunks_exact(self.width).enumerate() {
            let start = (self.top - top + y) * width + self.left - left;
            values[start..start + self.width].copy_from_slice(row);
        }
        // Turned over after each direction, twice in all.
        let values = smooth_and_turn(&smooth_and_turn(&values, width, reach), height, reach);
        Self { left, top, width, values }
    }
}

/// Smooths along the rows, and makes a column of each.
fn smooth_and_turn(values: &[f32], width: usize, reach: usize) -> Vec<f32> {
    let height = values.len() / width;
    let mut turned = vec![0.0; values.len()];
    let (mut row, mut sums) = (Vec::with_capacity(width), vec![0.0f32; width + 1]);
    let part = 1.0 / (2 * reach + 1) as f32;
    for (y, source) in values.chunks_exact(width).enumerate() {
        row.clear();
        row.extend_from_slice(source);
        for _ in 0..3 {
            for (i, value) in row.iter().enumerate() {
                sums[i + 1] = sums[i] + value;
            }
            for (i, value) in row.iter_mut().enumerate() {
                *value = (sums[(i + reach + 1).min(width)] - sums[i.saturating_sub(reach)]) * part;
            }
        }
        for (x, value) in row.iter().enumerate() {
            turned[x * height + y] = *value;
        }
    }
    turned
}

fn note(change: &mut [f32], stride: usize, from: Point, to: Point) {
    let (sign, [x0, y0], [x1, y1]) = if from[1] < to[1] { (1.0, from, to) } else { (-1.0, to, from) };
    if y0 == y1 {
        return;
    }
    let slope = (x1 - x0) / (y1 - y0);
    let rows = change.chunks_exact_mut(stride).enumerate();
    let first = y0.max(0.0) as usize;
    for (y, row) in rows.skip(first).take_while(|(y, _)| (*y as f32) < y1) {
        let (upper, lower) = (y0.max(y as f32), y1.min(y as f32 + 1.0));
        if lower <= upper {
            continue;
        }
        let (a, b) = (x0 + (upper - y0) * slope, x0 + (lower - y0) * slope);
        let (left, right) = (a.min(b), a.max(b));
        let tall = (lower - upper) * sign;
        let (start, end) = (left as usize, (right.ceil() as usize).max(left as usize + 1));
        // The part of this piece of line that lies left of a column's right edge, on average over the column.
        let mut before = 0.0;
        for x in start..=end {
            let edge = (x + 1) as f32;
            let after = if right <= x as f32 {
                1.0
            } else if right - left < 1e-4 {
                (edge - left).clamp(0.0, 1.0)
            } else {
                let area = |at: f32| {
                    let t = (at - left).clamp(0.0, right - left);
                    t * t / 2.0 / (right - left) + (at - right).max(0.0)
                };
                area(edge) - area(x as f32)
            };
            if let Some(cell) = row.get_mut(x) {
                *cell += tall * (after - before);
            }
            before = after;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painted(corners: &[Point]) -> Vec<u8> {
        let ends = corners.iter().zip(corners.iter().cycle().skip(1));
        let curves = ends.map(|(a, b)| [*a, [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0], *b]).collect();
        let mut ink = Ink::default();
        ink.add(&Glyph { advance: 0.0, curves }, [0.0, 0.0], 1.0);
        let mut canvas = Canvas::new();
        ink.paint(&mut canvas, Rgb::WHITE);
        canvas.pixels.iter().map(|pixel| pixel[0]).collect()
    }

    #[test]
    fn coverage_is_exact() {
        let picture = painted(&[[10.25, 30.0], [20.5, 30.0], [20.5, 40.75], [10.25, 40.75]]);
        let at = |x: usize, y: usize| f32::from(picture[y * SIZE + x]) / 255.0;
        for (x, y, cover) in [(10, 35, 0.75), (15, 35, 1.0), (20, 35, 0.5), (15, 40, 0.75), (10, 40, 0.5625), (9, 35, 0.0), (21, 35, 0.0)] {
            assert!((at(x, y) - cover).abs() < 0.01, "{x},{y}: {} instead of {cover}", at(x, y));
        }
        assert_eq!((at(15, 29), at(15, 41)), (0.0, 0.0));
    }

    /// Slanted lines, in either direction round, and partly outside of the picture.
    #[test]
    fn all_of_a_shape_is_painted() {
        let area = |picture: Vec<u8>| picture.iter().map(|v| f32::from(*v)).sum::<f32>() / 255.0;
        let mut shape = vec![[100.3, 20.1], [160.9, 87.4], [71.2, 203.8], [33.3, 77.7]];
        let double = |s: &[Point]| s.iter().zip(s.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f32>();
        let expected = double(&shape).abs() / 2.0;
        assert!((area(painted(&shape)) / expected - 1.0).abs() < 0.002);
        shape.reverse();
        assert!((area(painted(&shape)) / expected - 1.0).abs() < 0.002);
        // Half of this one is to the left of the picture, and half of the rest above it.
        let outside = painted(&[[-50.0, -40.0], [50.0, -40.0], [50.0, 40.0], [-50.0, 40.0]]);
        assert!((area(outside) - 2000.0).abs() < 1.0);
    }
}
