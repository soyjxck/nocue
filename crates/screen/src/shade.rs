// SPDX-License-Identifier: GPL-3.0-or-later
// OKLab conversion from Björn Ottosson, https://bottosson.github.io/posts/oklab/ (public domain, also MIT).
//! Colour maths in OKLab, where equal steps look equal.
use nocue_core::color::Rgb;

#[derive(Clone, Copy)]
struct Lab {
    l: f64,
    a: f64,
    b: f64,
}

/// WCAG contrast: 1 is invisible, 21 is black on white.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (x, y) = (luminance(a) + 0.05, luminance(b) + 0.05);
    if x > y { x / y } else { y / x }
}

pub fn mix(from: Rgb, to: Rgb, amount: f64) -> Rgb {
    let (x, y) = (Lab::from(from), Lab::from(to));
    let part = |from: f64, to: f64| from + (to - from) * amount;
    Lab { l: part(x.l, y.l), a: part(x.a, y.a), b: part(x.b, y.b) }.into()
}

/// Goes round the colour wheel the short way: a straight line from blue to amber is grey in the middle.
pub fn turn(from: Rgb, to: Rgb, amount: f64) -> Rgb {
    let (Some(start), Some(end)) = (hue(from), hue(to)) else { return mix(from, to, amount) };
    let (x, y) = (Lab::from(from), Lab::from(to));
    let chroma = x.chroma() * (1.0 - amount) + y.chroma() * amount;
    let way = (end - start + 540.0) % 360.0 - 180.0;
    Lab::polar(x.l + (y.l - x.l) * amount, chroma, start + way * amount).into()
}

/// The colour itself when it stands out enough, or else the nearest tint or shade of it that reaches `better`.
pub fn legible(color: Rgb, back: Rgb, enough: f64, better: f64) -> Rgb {
    if contrast(color, back) >= enough {
        return color;
    }
    let (white, black) = (contrast(Rgb::WHITE, back), contrast(Rgb::BLACK, back));
    let goal = better.min(white.max(black) - 0.01);
    let mut best = if white >= black { Rgb::WHITE } else { Rgb::BLACK };
    let mut least = 1.0;
    for (pole, reach) in [(Rgb::WHITE, white), (Rgb::BLACK, black)] {
        if reach < goal {
            continue;
        }
        let (mut low, mut high) = (0.0, 1.0);
        while high - low > 0.01 {
            let middle = (low + high) / 2.0;
            if contrast(mix(color, pole, middle), back) < goal { low = middle } else { high = middle }
        }
        if high < least {
            (least, best) = (high, mix(color, pole, high));
        }
    }
    best
}

/// In degrees: 30 is red, 75 amber, 145 green, 235 sky blue, 305 violet. `None` for greys.
pub fn hue(color: Rgb) -> Option<f64> {
    let lab = Lab::from(color);
    (lab.chroma() >= 0.04).then(|| lab.b.atan2(lab.a).to_degrees().rem_euclid(360.0))
}

/// The same lightness in another hue, and never pale.
pub fn with_hue(color: Rgb, degrees: f64) -> Rgb {
    let lab = Lab::from(color);
    Lab::polar(lab.l, lab.chroma().max(0.16), degrees).into()
}

fn luminance(c: Rgb) -> f64 {
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

fn linear(value: u8) -> f64 {
    let v = f64::from(value) / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn encoded(value: f64) -> u8 {
    let v = value.clamp(0.0, 1.0);
    (255.0 * if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }).round() as u8
}

impl Lab {
    fn polar(l: f64, chroma: f64, degrees: f64) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self { l, a: chroma * cos, b: chroma * sin }
    }

    fn chroma(self) -> f64 {
        self.a.hypot(self.b)
    }
}

impl From<Rgb> for Lab {
    fn from(c: Rgb) -> Self {
        let (r, g, b) = (linear(c.r), linear(c.g), linear(c.b));
        let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
        let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
        let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
        Self {
            l: 0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
            a: 1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
            b: 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
        }
    }
}

impl From<Lab> for Rgb {
    fn from(c: Lab) -> Self {
        let l = (c.l + 0.396_337_777_4 * c.a + 0.215_803_757_3 * c.b).powi(3);
        let m = (c.l - 0.105_561_345_8 * c.a - 0.063_854_172_8 * c.b).powi(3);
        let s = (c.l - 0.089_484_177_5 * c.a - 1.291_485_548_0 * c.b).powi(3);
        Rgb::new(
            encoded(4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s),
            encoded(-1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s),
            encoded(-0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s),
        )
    }
}
