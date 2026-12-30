// SPDX-License-Identifier: GPL-3.0-or-later
//! Colours the way people pick them: a hue, how strong it is and how bright.

use nocue_core::color::Rgb;

/// Everything from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hsv {
    pub hue: f32,
    pub strength: f32,
    pub brightness: f32,
}

impl From<Rgb> for Hsv {
    fn from(color: Rgb) -> Self {
        let [r, g, b] = [color.r, color.g, color.b].map(|v| f32::from(v) / 255.0);
        let (most, least) = (r.max(g).max(b), r.min(g).min(b));
        let range = most - least;
        let hue = if range == 0.0 {
            0.0
        } else if most == r {
            (g - b) / range
        } else if most == g {
            2.0 + (b - r) / range
        } else {
            4.0 + (r - g) / range
        };
        Self { hue: (hue / 6.0).rem_euclid(1.0), strength: if most == 0.0 { 0.0 } else { range / most }, brightness: most }
    }
}

impl From<Hsv> for Rgb {
    fn from(Hsv { hue, strength, brightness }: Hsv) -> Self {
        let part = |n: f32| {
            let k = (n + hue * 6.0).rem_euclid(6.0);
            let value = brightness - brightness * strength * k.min(4.0 - k).clamp(0.0, 1.0);
            (value.clamp(0.0, 1.0) * 255.0).round() as u8
        };
        Rgb::new(part(5.0), part(3.0), part(1.0))
    }
}

impl Hsv {
    /// Grey has no hue and black has no strength. Keeping the last ones stops the markers from jumping to a corner.
    #[must_use]
    pub fn moved_to(self, color: Rgb) -> Self {
        if Rgb::from(self) == color {
            return self;
        }
        let mut next = Self::from(color);
        if next.brightness == 0.0 {
            next.strength = self.strength;
        }
        if next.strength == 0.0 || next.brightness == 0.0 {
            next.hue = self.hue;
        }
        next
    }

    pub fn pure_hue(self) -> Rgb {
        Self { strength: 1.0, brightness: 1.0, ..self }.into()
    }
}

/// One row of colours that look right on LEDs, which show pale shades as white.
pub const PRESETS: [Rgb; 9] = [
    Rgb::new(0xFF, 0, 0),
    Rgb::new(0xFF, 0x5A, 0),
    Rgb::new(0xFF, 0xB4, 0),
    Rgb::new(0x28, 0xE0, 0x28),
    Rgb::new(0, 0xC8, 0xFF),
    Rgb::new(0, 0x50, 0xFF),
    Rgb::new(0x82, 0x28, 0xFF),
    Rgb::new(0xFF, 0x28, 0x96),
    Rgb::WHITE,
];

/// The nearest everyday name, for people who can't see the colour.
pub fn name(color: Rgb) -> &'static str {
    const KNOWN: [(&str, Rgb); 15] = [
        ("Black", Rgb::BLACK),
        ("White", Rgb::WHITE),
        ("Grey", Rgb::new(128, 128, 128)),
        ("Red", Rgb::new(255, 0, 0)),
        ("Orange", Rgb::new(255, 110, 0)),
        ("Yellow", Rgb::new(255, 215, 0)),
        ("Lime", Rgb::new(160, 255, 0)),
        ("Green", Rgb::new(0, 200, 40)),
        ("Mint", Rgb::new(0, 255, 160)),
        ("Cyan", Rgb::new(0, 220, 255)),
        ("Light blue", Rgb::new(90, 180, 255)),
        ("Blue", Rgb::new(0, 70, 255)),
        ("Purple", Rgb::new(130, 40, 255)),
        ("Magenta", Rgb::new(255, 0, 220)),
        ("Pink", Rgb::new(255, 90, 160)),
    ];
    let square = |a: u8, b: u8| i32::from(a.abs_diff(b)).pow(2);
    let distance = |known: Rgb| 2 * square(known.r, color.r) + 4 * square(known.g, color.g) + 3 * square(known.b, color.b);
    KNOWN.iter().min_by_key(|(_, known)| distance(*known)).map_or("Colour", |(name, _)| name)
}

/// A code somebody typed, with or without the "#".
pub fn parse(text: &str) -> Option<Rgb> {
    format!("#{}", text.trim().trim_start_matches('#')).parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_survive_the_round_trip() {
        for color in PRESETS.into_iter().chain([Rgb::BLACK, Rgb::new(1, 2, 3), Rgb::new(200, 100, 50), Rgb::new(17, 254, 128)]) {
            assert_eq!(Rgb::from(Hsv::from(color)), color, "{color}");
        }
    }

    #[test]
    fn grey_and_black_keep_the_hue() {
        let blue = Hsv::from(Rgb::new(0, 0, 255));
        let white = blue.moved_to(Rgb::WHITE);
        assert_eq!((white.hue, white.strength, white.brightness), (blue.hue, 0.0, 1.0));
        let black = blue.moved_to(Rgb::BLACK);
        assert_eq!((black.hue, black.strength, black.brightness), (blue.hue, 1.0, 0.0));
        assert_eq!(white.pure_hue(), Rgb::new(0, 0, 255));
    }

    #[test]
    fn colours_have_everyday_names() {
        assert_eq!(name(Rgb::new(0, 0x78, 0xFF)), "Blue");
        assert_eq!(name(Rgb::new(0x9B, 0x2C, 0xFF)), "Purple");
        assert_eq!(name(Rgb::new(0x4C, 0xC2, 0xFF)), "Light blue");
        assert_eq!(name(Rgb::new(250, 250, 250)), "White");
        let mut names = PRESETS.map(name).to_vec();
        names.dedup();
        assert_eq!(names.len(), PRESETS.len(), "two neighbours sound the same: {names:?}");
    }

    #[test]
    fn typed_codes_are_read_generously() {
        assert_eq!(parse(" #4cc2ff "), Some(Rgb::new(0x4C, 0xC2, 0xFF)));
        assert_eq!(parse("4CC2FF"), Some(Rgb::new(0x4C, 0xC2, 0xFF)));
        for wrong in ["", "#", "blue", "#12345", "#1234567"] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
    }
}
