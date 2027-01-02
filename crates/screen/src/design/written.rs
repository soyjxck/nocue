// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::HashMap;

use nocue_core::{
    color::Rgb,
    screen::{Align, Typeface},
};

use crate::{
    canvas::{Canvas, MIDDLE, Point},
    letters::{Cover, Ink, Letters, Typefaces},
};

/// How something is written.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub typeface: Typeface,
    pub align: Align,
    pub color: Rgb,
    /// For the name and the unit of a number.
    pub muted: Rgb,
    pub glow: f32,
    /// Behind it, so that it can be read on a picture.
    pub shadow: Option<Rgb>,
}

/// A reading, or the time.
#[derive(Clone, Debug, PartialEq)]
pub struct Number {
    /// `y` is the middle line of the figures.
    pub x: f32,
    pub y: f32,
    pub height: f32,
    pub room: f32,
    pub style: Style,
    /// `None` when there is no reading: drawn as a dash, never as 0.
    pub value: Option<String>,
    pub unit: &'static str,
    pub name: String,
    pub is_name_above: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Words {
    /// `y` is the middle line of the capitals.
    pub x: f32,
    pub y: f32,
    pub height: f32,
    pub room: f32,
    pub style: Style,
    pub text: String,
}

/// The unit hangs to the right of a centred number and pulls it only a little out of the middle.
const PULL: f32 = 0.35;
/// How large the unit is, compared with the number.
const UNIT: f32 = 0.36;

impl Number {
    pub fn draw(&self, canvas: &mut Canvas, stamps: &mut Stamps) {
        let Style { typeface, align, .. } = self.style;
        let letters = stamps.typefaces.get(typeface);
        let usual = self.height / letters.cap;
        // Longer units have no room beside the number and go with the name, if there is one.
        let (beside, name) = match self.unit.chars().count() {
            0 | 1 => (self.unit, self.name.clone()),
            _ if self.name.is_empty() => (self.unit, String::new()),
            _ => ("", format!("{} {}", self.name, self.unit)),
        };
        let dash = "−";
        let value = self.value.as_deref().unwrap_or(dash);
        let wide = letters.width(value);
        let hang = match beside {
            _ if self.value.is_none() => 0.0,
            "" => 0.0,
            "°" => 0.2,
            unit => 0.04 + letters.fit(unit, UNIT, f32::MAX).map_or(0.0, |unit| unit.width()),
        };
        let needed = if align == Align::Middle { wide + 2.0 * (1.0 - PULL) * hang } else { wide + hang };
        let size = usual.min(self.room / needed);
        let (x, y) = (MIDDLE + self.x, MIDDLE + self.y);
        let left = match align {
            Align::Middle => x - (wide / 2.0 + hang * PULL) * size,
            Align::Left => x,
            Align::Right => x - (wide + hang) * size,
        };
        let cap = letters.cap;
        let color = if self.value.is_some() { self.style.color } else { self.style.muted };
        stamps.put(canvas, &self.style, color, What::Figures(value), [left, y], size);

        let right = left + wide * size;
        if hang > 0.0 {
            let (what, at) = match beside {
                "°" => (What::Degree, [right, y]),
                // As high as the top of the figures, or on their line if it is a long one.
                _ if beside.chars().count() == 1 => (What::Unit(beside), [right + size * 0.04, y - cap * size / 2.0 + cap * size * UNIT]),
                _ => (What::Unit(beside), [right + size * 0.04, y + cap * size / 2.0]),
            };
            let size = if beside == "°" { size } else { size * UNIT };
            stamps.put(canvas, &self.style, self.style.muted, what, at, size);
        }

        // Small numbers need names that are not much smaller, or nobody could read them.
        let height = 12.0 + self.height * 0.095;
        let gap = 6.0 + self.height * 0.16;
        let half = self.height / 2.0;
        let words = Words {
            x: self.x,
            y: self.y + if self.is_name_above { -half - gap - height / 2.0 } else { half + gap + height / 2.0 },
            height,
            room: self.room,
            style: Style { color: self.style.muted, glow: self.style.glow * 0.6, ..self.style.clone() },
            text: name,
        };
        words.draw(canvas, stamps);
    }
}

impl Words {
    pub fn draw(&self, canvas: &mut Canvas, stamps: &mut Stamps) {
        let letters = stamps.typefaces.get(self.style.typeface);
        let size = self.height / letters.cap;
        let Some(fitted) = letters.fit(&self.text, size, self.room) else { return };
        let x = MIDDLE + self.x;
        let left = match self.style.align {
            Align::Middle => x - fitted.width() / 2.0,
            Align::Left => x,
            Align::Right => x - fitted.width(),
        };
        let at = [left, MIDDLE + self.y + self.height / 2.0];
        stamps.put(canvas, &self.style, self.style.color, What::Words(&self.text, self.room), at, size);
    }
}

#[derive(Clone, Copy)]
enum What<'a> {
    /// At their left end and their middle line.
    Figures(&'a str),
    Degree,
    /// At their left end and the line they stand on.
    Unit(&'a str),
    /// And the room there is for them.
    Words(&'a str, f32),
}

/// Whatever is written looks the same in the next frame, so it is only worked out once.
#[derive(Default)]
pub struct Stamps {
    typefaces: Typefaces,
    stamps: HashMap<Key, Stamp>,
    round: u64,
}

struct Stamp {
    cover: Cover,
    halo: Option<Cover>,
    used: u64,
}

/// The typeface, what kind of writing, the text, and all numbers bit by bit.
type Key = (u8, u8, String, [u32; 5]);

/// So many pixels of them are kept, four bytes each. The usual designs have a tenth of that.
const KEPT: usize = 2_000_000;

impl Stamps {
    pub fn plain(&self) -> &Letters {
        self.typefaces.get(Typeface::Plain)
    }

    /// Before a frame.
    pub fn tidy(&mut self) {
        self.round += 1;
        let pixels = |stamp: &Stamp| stamp.cover.values.len() + stamp.halo.as_ref().map_or(0, |halo| halo.values.len());
        if self.stamps.values().map(pixels).sum::<usize>() > KEPT {
            let recent = self.round.saturating_sub(2);
            self.stamps.retain(|_, stamp| stamp.used >= recent);
        }
    }

    fn put(&mut self, canvas: &mut Canvas, style: &Style, color: Rgb, what: What<'_>, at: Point, size: f32) {
        // Light spreads further than a shadow, which only has to keep a letter apart from what is behind it.
        let soft = if style.glow > 0.0 {
            (size * 0.085).clamp(3.0, 13.0)
        } else if style.shadow.is_some() {
            (size * 0.062).clamp(3.0, 8.0)
        } else {
            0.0
        };
        let (kind, text, room) = match what {
            What::Figures(text) => (0, text, 0.0),
            What::Degree => (1, "", 0.0),
            What::Unit(text) => (2, text, f32::MAX),
            What::Words(text, room) => (3, text, room),
        };
        let numbers = [at[0], at[1], size, room, soft].map(f32::to_bits);
        let key = (style.typeface as u8, kind, text.to_string(), numbers);
        let round = self.round;
        if !self.stamps.contains_key(&key) {
            let Some(stamp) = make(self.typefaces.get(style.typeface), what, at, size, soft) else { return };
            self.stamps.insert(key.clone(), stamp);
        }
        let Some(stamp) = self.stamps.get_mut(&key) else { return };
        stamp.used = round;
        match (&stamp.halo, style.shadow) {
            (Some(halo), _) if style.glow > 0.0 => halo.paint(canvas, color, style.glow * 1.5),
            (Some(halo), Some(shadow)) => halo.paint(canvas, shadow, 1.9),
            _ => {}
        }
        stamp.cover.paint(canvas, color, 1.0);
    }
}

fn make(letters: &Letters, what: What<'_>, at: Point, size: f32, soft: f32) -> Option<Stamp> {
    let mut ink = Ink::default();
    match what {
        What::Figures(text) => letters.write_figures(&mut ink, text, at, size),
        What::Degree => letters.write_degree(&mut ink, at, size),
        What::Unit(text) => letters.fit(text, size, f32::MAX)?.write(&mut ink, at),
        What::Words(text, room) => letters.fit(text, size, room)?.write(&mut ink, at),
    }
    let cover = ink.cover()?;
    let halo = (soft > 0.0).then(|| cover.blurred(soft));
    Some(Stamp { cover, halo, used: 0 })
}
