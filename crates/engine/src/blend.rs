// SPDX-License-Identifier: GPL-3.0-or-later
//! Colour maths for the lighting effects.
use nocue_core::color::Rgb;

/// Mixes light instead of bytes, because halfway between two byte values is dark and brownish. Where two colours cancel out, most of the
/// white that appears is taken away again: blue to yellow then passes through violet instead of grey.
pub(crate) fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let light = |a: f64, b: f64| (a * a + (b * b - a * a) * t).sqrt();
    let between = |a: f64, b: f64| a + (b - a) * t;
    let ([red_a, green_a, blue_a], [red_b, green_b, blue_b]) = (parts(a), parts(b));
    let (red, green, blue) = (light(red_a, red_b), light(green_a, green_b), light(blue_a, blue_b));
    let (high_a, high_b) = (red_a.max(green_a).max(blue_a), red_b.max(green_b).max(blue_b));
    let (high, bright) = (red.max(green).max(blue), light(high_a, high_b));
    if high <= 0.0 || bright <= 0.0 {
        return Rgb::BLACK;
    }
    // White that the two colours already have is wanted and stays.
    let own_white = between(red_a.min(green_a).min(blue_a), red_b.min(green_b).min(blue_b));
    let remove = 0.75 * (red.min(green).min(blue) - own_white).max(0.0);
    // Mixed light stays bright until just before the end. That suits two bright colours, but a fade to black should be even.
    let even = between(high_a, high_b) / bright;
    let stretch = high * even / (high - remove);
    Rgb::new(byte((red - remove) * stretch), byte((green - remove) * stretch), byte((blue - remove) * stretch))
}

/// Walks through all colours and back to the first as `at` goes from 0 up to 1, resting a little on each. One colour fades to black and back.
pub(crate) fn cycle(colors: &[Rgb], at: f64) -> Rgb {
    let first = colors.first().copied().unwrap_or_default();
    let fade = [first, Rgb::BLACK];
    let colors = if colors.len() < 2 { &fade } else { colors };
    let place = at * colors.len() as f64;
    let from = place as usize;
    let mut walk = colors.iter().copied().skip(from);
    let start = walk.next().unwrap_or(first);
    mix(start, walk.next().unwrap_or(first), ease(place - from as f64))
}

/// From the first colour at 0 to the last at 1.
pub(crate) fn ramp(colors: &[Rgb], at: f64) -> Rgb {
    let place = at.clamp(0.0, 1.0) * colors.len().saturating_sub(1) as f64;
    let from = place as usize;
    let mut walk = colors.iter().copied().skip(from);
    let start = walk.next().unwrap_or_default();
    mix(start, walk.next().unwrap_or(start), place - from as f64)
}

/// The full colour wheel: red at 0, green at a third, blue at two thirds, red again at 1.
pub(crate) fn hue(at: f64) -> Rgb {
    let place = at * 6.0;
    // Full for two sixths of the wheel, off for two, and a straight ramp between them.
    let part = |place: f64| {
        let place = if place >= 6.0 { place - 6.0 } else { place };
        byte(255.0 * ((place - 3.0).abs() - 1.0).clamp(0.0, 1.0))
    };
    Rgb::new(part(place), part(place + 4.0), part(place + 2.0))
}

pub(crate) fn add(a: Rgb, b: Rgb) -> Rgb {
    Rgb::new(a.r.saturating_add(b.r), a.g.saturating_add(b.g), a.b.saturating_add(b.b))
}

/// The stronger light wins, channel by channel. Unlike a sum, it never runs into the limit.
pub(crate) fn brighter(a: Rgb, b: Rgb) -> Rgb {
    Rgb::new(a.r.max(b.r), a.g.max(b.g), a.b.max(b.b))
}

/// The same as `Rgb::scale` for a level from 0 to 1, but cheap enough for every LED of every frame.
pub(crate) fn dim(color: Rgb, level: f64) -> Rgb {
    let part = |value: u8| byte(f64::from(value) * level);
    Rgb::new(part(color.r), part(color.g), part(color.b))
}

/// 0 to 1 with a soft start and end, so that the chosen colours last longer than the mixtures between them.
pub(crate) fn ease(t: f64) -> f64 {
    t * t * t * (t * (6.0 * t - 15.0) + 10.0)
}

fn parts(color: Rgb) -> [f64; 3] {
    [f64::from(color.r), f64::from(color.g), f64::from(color.b)]
}

/// Rounds half up. The conversion itself stops at 0 and 255.
fn byte(value: f64) -> u8 {
    (value + 0.5) as u8
}
