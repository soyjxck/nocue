// SPDX-License-Identifier: GPL-3.0-or-later
//! The last minutes of a sensor as a line.

use std::fmt::Write;

use crate::logic::history::SECONDS;

#[derive(Default)]
pub struct Line {
    pub line: String,
    pub area: String,
    /// How far down the newest value is, in percent.
    pub dot: Option<f32>,
    /// The ends of the scale it was drawn on.
    pub scale: (f32, f32),
}

const HEIGHT: f32 = 100.0;

/// How far down a value is on a scale, in percent.
pub fn down(value: f32, (low, high): (f32, f32)) -> f32 {
    HEIGHT * (1.0 - (value - low) / (high - low))
}

/// The last minutes as path commands on a field of 300 by 100, with the newest value at the right. Gaps in the readings stay gaps. The scale
/// only gets longer when there is something past its ends.
pub fn draw_line(values: &[Option<f32>], (low, high): (f32, f32)) -> Line {
    const WIDTH: f32 = 300.0;
    let known = || values.iter().flatten().copied();
    let (least, most) = (known().fold(f32::INFINITY, f32::min), known().fold(f32::NEG_INFINITY, f32::max));
    if values.len() < 2 || least > most {
        return Line { scale: (low, high), ..Line::default() };
    }
    let scale = (low.min(least - 1.0), high.max(most + 2.0));
    // The left end is five minutes ago, also when nobody has listened for that long.
    let across = |i: usize| WIDTH - (values.len() - 1 - i) as f32 * WIDTH / (SECONDS - 1) as f32;
    // One value every few seconds keeps sensors that report whole degrees from drawing a comb.
    let step = (values.len() / 100).max(1);
    let mut drawn = Line { dot: values.last().copied().flatten().map(|v| down(v, scale)), scale, ..Line::default() };
    let mut pen: Option<f32> = None;
    for (i, value) in values.iter().enumerate() {
        let Some(value) = value else {
            if let Some(x) = pen.take() {
                let _ = write!(drawn.area, "L{x:.1} {HEIGHT} Z ");
            }
            continue;
        };
        if pen.is_some() && !i.is_multiple_of(step) && i != values.len() - 1 {
            continue;
        }
        let (x, y) = (across(i), down(*value, scale));
        // Writing to a string never fails.
        let _ = match pen {
            Some(_) => write!(drawn.line, "L{x:.1} {y:.1} ").and_then(|()| write!(drawn.area, "L{x:.1} {y:.1} ")),
            None => write!(drawn.line, "M{x:.1} {y:.1} ").and_then(|()| write!(drawn.area, "M{x:.1} {HEIGHT} L{x:.1} {y:.1} ")),
        };
        pen = Some(x);
    }
    if let Some(x) = pen {
        let _ = write!(drawn.area, "L{x:.1} {HEIGHT} Z");
    }
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_shows_gaps_and_ends_at_the_newest_value() {
        let scale = (20.0, 60.0);
        let line = draw_line(&[Some(30.0), Some(31.0), None, Some(32.0), Some(40.0)], scale);
        assert_eq!(line.line.matches('M').count(), 2, "{}", line.line);
        assert_eq!(line.area.matches('Z').count(), 2);
        assert!(line.line.trim_end().ends_with("L300.0 50.0"), "in the middle of the scale: {}", line.line);
        assert_eq!((line.dot, line.scale), (Some(50.0), scale));
        assert_eq!(draw_line(&[Some(30.0), Some(30.0), None], scale).dot, None);
        for empty in [&[][..], &[None, None][..], &[Some(30.0)][..]] {
            assert!(draw_line(empty, scale).line.is_empty());
        }
        let start = |line: &Line| line.line[1..].split(' ').next().and_then(|x| x.parse::<f32>().ok());
        assert_eq!(start(&draw_line(&[Some(30.0); SECONDS], scale)), Some(0.0));
        assert!(start(&line).is_some_and(|x| x > 290.0), "a few seconds are a short line: {}", line.line);
    }

    #[test]
    fn a_scale_reaches_every_value() {
        let line = draw_line(&[Some(15.0), Some(70.0)], (20.0, 60.0));
        assert_eq!(line.scale, (14.0, 72.0));
        assert!(line.dot.is_some_and(|dot| (0.0..10.0).contains(&dot)));
        // The limit moves with it.
        assert!(down(52.0, line.scale) > down(52.0, (20.0, 60.0)));
    }
}
