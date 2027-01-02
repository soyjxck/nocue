// SPDX-License-Identifier: GPL-3.0-or-later
//! Draws a scene. The screen is round, so everything stays inside the circle; the corners are never seen.
use nocue_core::{color::Rgb, screen::SCREEN_SIZE as SIZE};

use crate::{
    arc::Arc,
    canvas::{Canvas, MIDDLE, Pixel, opaque},
    clock::Clock,
    design::{Layers, Stamps},
    dial::{Dial, HEAT_STEPS, STEPS},
    letters::HEIGHT,
    media::over,
    palette::Palette,
    scene::{Face, Scene},
    shade, soften,
};

pub struct Painter {
    still: Still,
    stamps: Stamps,
    layers: Layers,
}

/// The part of a face that only changes with its colours, kept from the last time.
#[derive(Default)]
struct Still {
    of: Option<(&'static str, Palette, [Rgb; 2])>,
    pixels: Vec<Pixel>,
}

impl Still {
    fn draw(&mut self, canvas: &mut Canvas, of: (&'static str, Palette, [Rgb; 2]), draw: impl FnOnce(&mut Canvas)) {
        if self.of == Some(of) {
            canvas.pixels.copy_from_slice(&self.pixels);
        } else {
            draw(canvas);
            self.pixels.clone_from(&canvas.pixels);
            self.of = Some(of);
        }
    }
}

impl Painter {
    pub fn new() -> Self {
        Self { still: Still::default(), stamps: Stamps::default(), layers: Layers::default() }
    }

    /// `picture` is premultiplied, and only used by the faces that show one.
    pub fn draw(&mut self, canvas: &mut Canvas, scene: &Scene, picture: Option<&[Pixel]>) {
        let p = &scene.palette;
        let phase = scene.phase.unwrap_or(0);
        self.stamps.tidy();
        match &scene.face {
            Face::Gauge(dial) => self.gauge(canvas, p, dial),
            Face::Dual(first, second) => self.dual(canvas, p, first, second),
            Face::Clock(clock) => self.clock(canvas, p, clock),
            Face::Image { backdrop, is_missing, reading, overlay, .. } => {
                self.image(canvas, p, *backdrop, picture, reading.as_ref());
                if *is_missing {
                    self.message(canvas, p, ["No picture yet", "Choose one in noCUE"]);
                }
                overlay.iter().for_each(|part| part.draw(canvas, &mut self.stamps, phase));
            }
            Face::Design { ground, picture: of, parts } => {
                self.layers.draw(canvas, &mut self.stamps, (ground, of, picture), parts, phase);
            }
            Face::Message(lines) => {
                canvas.fill(p.back);
                self.message(canvas, p, *lines);
            }
        }
    }

    fn message(&self, canvas: &mut Canvas, p: &Palette, [what, advice]: [&str; 2]) {
        let letters = self.stamps.plain();
        letters.words(canvas, what, [MIDDLE, 226.0], 46.0, 360.0, p.text);
        letters.words(canvas, advice, [MIDDLE, 278.0], 32.0, 340.0, p.muted);
    }

    fn gauge(&mut self, canvas: &mut Canvas, p: &Palette, dial: &Dial) {
        let color = color(p, p.accent, dial);
        let arc = Arc { middle: [MIDDLE; 2], radius: 208.0, width: 28.0, from: 135.0, sweep: 270.0 };
        self.still.draw(canvas, ("gauge", *p, [color; 2]), |canvas| {
            canvas.shade_round(p.lit(color), p.back);
            arc.track(canvas, p.track);
        });
        fill(canvas, p, dial, color, &arc);
        self.number(canvas, p, dial, 236.0, 200.0, 336.0);
        self.label(canvas, dial, 420.0, 36.0, 236.0, p.muted);
    }

    /// Each number belongs to the arc on its side, and its name has the colour of that arc.
    fn dual(&mut self, canvas: &mut Canvas, p: &Palette, first: &Dial, second: &Dial) {
        let (above, below) = (color(p, p.accent, first), color(p, p.second, second));
        let words = |dial: &Dial, color: Rgb| if dial.value.is_some() { p.for_words(color) } else { p.muted };
        let upper = Arc { middle: [MIDDLE; 2], radius: 212.0, width: 22.0, from: 192.0, sweep: 156.0 };
        let lower = Arc { from: 168.0, sweep: -156.0, ..upper };
        self.still.draw(canvas, ("dual", *p, [above, below]), |canvas| {
            canvas.shade_down(p.lit(above), p.back, p.lit(below));
            upper.track(canvas, p.track);
            lower.track(canvas, p.track);
        });
        fill(canvas, p, first, above, &upper);
        fill(canvas, p, second, below, &lower);
        self.label(canvas, first, 94.0, 30.0, 190.0, words(first, above));
        self.number(canvas, p, first, 163.0, 144.0, 330.0);
        self.number(canvas, p, second, 317.0, 144.0, 330.0);
        self.label(canvas, second, 407.0, 30.0, 190.0, words(second, below));
    }

    fn clock(&mut self, canvas: &mut Canvas, p: &Palette, Clock { time, half_day, date, second }: &Clock) {
        self.still.draw(canvas, ("clock", *p, [p.accent; 2]), |canvas| canvas.shade_round(p.lit(p.accent), p.back));
        // The seconds: a tail that grows brighter towards the current one.
        for tick in 0..60u8 {
            let bright = if tick > *second { 0.0 } else { 0.3 + 0.7 * f64::from(tick + 1) / f64::from(second + 1) };
            let (sin, cos) = (f32::from(tick) * 6.0).to_radians().sin_cos();
            let at = |radius: f32| [MIDDLE + radius * sin, MIDDLE - radius * cos];
            let inner = if tick == *second { 199.0 } else { 205.0 };
            canvas.line(at(219.0), at(inner), 6.0, shade::mix(p.track, p.accent, bright));
        }
        let letters = self.stamps.plain();
        letters.words(canvas, half_day, [MIDDLE, 126.0], 32.0, 120.0, p.for_words(p.accent));
        letters.figures(canvas, time, [MIDDLE, 214.0], 156.0, p.text);
        letters.words(canvas, date, [MIDDLE, 330.0], 36.0, 300.0, p.muted);
    }

    /// The picture matters most here, so the reading is small and stays below the middle.
    fn image(&self, canvas: &mut Canvas, p: &Palette, backdrop: Rgb, picture: Option<&[Pixel]>, reading: Option<&Dial>) {
        canvas.fill(backdrop);
        if let Some(picture) = picture {
            let behind = opaque(backdrop);
            for (pixel, above) in canvas.pixels.iter_mut().zip(picture) {
                *pixel = over(*above, behind);
            }
        }
        let Some(dial) = reading else { return };
        if picture.is_some() {
            let tone = if p.is_text_dark() { Rgb::WHITE } else { Rgb::BLACK };
            soften::soften(canvas, tone);
        }
        self.number(canvas, p, dial, 375.0, 96.0, 290.0);
        self.label(canvas, dial, 441.0, 27.0, 180.0, p.text);
    }

    /// `room` is the width there is for the number and its unit at this height.
    fn number(&self, canvas: &mut Canvas, p: &Palette, dial: &Dial, y: f32, size: f32, room: f32) {
        // The unit hangs to the right of the number and pulls it only a little out of the middle.
        const PULL: f32 = 0.35;
        let Some(value) = &dial.value else {
            let half = size * 0.19;
            canvas.line([MIDDLE - half, y], [MIDDLE + half, y], size * 0.09, p.muted);
            return;
        };
        let hang = match dial.unit {
            "°" => 0.2,
            "V" | "A" => 0.28,
            "%" => 0.36,
            "W" => 0.4,
            _ => 0.0,
        };
        let letters = self.stamps.plain();
        let width = letters.width(value);
        let size = size.min(room / (width + 2.0 * (1.0 - PULL) * hang));
        let x = MIDDLE - hang * PULL * size;
        letters.figures(canvas, value, [x, y], size, p.text);

        let (right, top) = (x + width / 2.0 * size, y - HEIGHT * size / 2.0);
        if dial.unit == "°" {
            canvas.ring([right + size * 0.1, top + size * 0.095], size * 0.072, size * 0.047, p.muted);
        } else if hang > 0.0 {
            let small = size * 0.36;
            letters.unit(canvas, dial.unit, [right + size * 0.04, top + HEIGHT * small], small, p.muted);
        }
    }

    /// Longer units have no room beside the number and go with the name.
    fn label(&self, canvas: &mut Canvas, dial: &Dial, baseline: f32, size: f32, room: f32, color: Rgb) {
        let text = if dial.unit.chars().count() > 1 { format!("{} {}", dial.label, dial.unit) } else { dial.label.clone() };
        self.stamps.plain().words(canvas, &text, [MIDDLE, baseline], size, room, color);
    }
}

fn color(p: &Palette, color: Rgb, dial: &Dial) -> Rgb {
    if dial.value.is_some() { p.heated(color, f64::from(dial.heat) / f64::from(HEAT_STEPS)) } else { p.track }
}

fn fill(canvas: &mut Canvas, p: &Palette, dial: &Dial, color: Rgb, arc: &Arc) {
    if dial.value.is_some() {
        // Never quite empty: the lowest reading is a dot, a missing one is nothing at all.
        arc.fill(canvas, p, f32::from(dial.fill.max(1)) / f32::from(STEPS), color);
    }
}

const _: () = assert!(SIZE == 480, "The faces are laid out for this size.");

#[cfg(all(test, target_os = "linux"))]
#[test]
fn new_painters_share_the_desktop_font() {
    let (first, second) = (Painter::new(), Painter::new());
    assert!(std::ptr::eq(first.stamps.plain(), second.stamps.plain()));
}
