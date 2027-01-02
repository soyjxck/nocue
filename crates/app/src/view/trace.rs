// SPDX-License-Identifier: GPL-3.0-or-later
//! The paths from pages::trace use a 300 by 100 field. The stage uses the same commands in logical pixels.

use gpui::{
    Bounds, Div, LineCap, LineJoin, Path, PathBuilder, PathStyle, Pixels, Point, Rgba, StrokeOptions, canvas, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, relative,
};

use super::Palette;
use crate::Temperature;

pub(super) fn stroke(width: f32) -> PathBuilder {
    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }))
}

/// Only the absolute commands emitted by the app. Each M starts a new run after a gap in the readings.
pub(super) fn path(mut pen: PathBuilder, commands: &str, origin: Point<Pixels>, scale: (f32, f32)) -> Option<Path> {
    let mut words = commands.split_ascii_whitespace();
    let number = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite());
    let at = |x, y| point(origin.x + px(x * scale.0), origin.y + px(y * scale.1));
    while let Some(word) = words.next() {
        if word == "Z" {
            pen.close();
            continue;
        }
        let (op, x) = word.split_at_checked(1)?;
        let first = at(number(x)?, number(words.next()?)?);
        match op {
            "M" => pen.move_to(first),
            "L" => pen.line_to(first),
            "C" => {
                let mut pair = || Some(at(number(words.next()?)?, number(words.next()?)?));
                let second = pair()?;
                pen.cubic_bezier_to(pair()?, first, second);
            }
            _ => return None,
        }
    }
    pen.build().ok()
}

pub(in crate::view) fn small(line: String, dot: f32, palette: Palette) -> Div {
    chart(line, dot, None, palette.soft, palette)
}

pub(super) fn main(tile: &Temperature, ink: Rgba, palette: Palette) -> Div {
    chart(tile.line.clone(), tile.dot, Some(tile), ink, palette)
}

fn chart(line: String, dot: f32, tile: Option<&Temperature>, ink: Rgba, p: Palette) -> Div {
    let mut plot = div().relative().size_full().min_w_0();
    if line.is_empty() {
        return plot;
    }
    let area = tile.filter(|t| !p.contrast && !t.area.is_empty()).map(|t| t.area.clone());
    let limit = tile.filter(|t| (0.0..=100.0).contains(&t.limit));
    let height = limit.map(|t| t.limit / 100.0);
    let weight = if tile.is_some() { 2.6 } else { 1.7 };
    plot = plot.child(
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, (), window, _| {
                let scale = (f32::from(bounds.size.width) / 300.0, f32::from(bounds.size.height) / 100.0);
                if scale.0 <= 0.0 || scale.1 <= 0.0 {
                    return;
                }
                if let Some(area) = area
                    && let Some(fill) = path(PathBuilder::fill(), &area, bounds.origin, scale)
                {
                    let top = linear_color_stop(ink.opacity(0.09), 0.0);
                    let bottom = linear_color_stop(ink.opacity(0.02), 1.0);
                    window.paint_path(fill, linear_gradient(180.0, top, bottom));
                }
                if let Some(trace) = path(stroke(weight), &line, bounds.origin, scale) {
                    window.paint_path(trace, ink);
                }
                if let Some(fraction) = height {
                    let y = bounds.top() + bounds.size.height * fraction;
                    let mut pen = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.), px(4.)]);
                    pen.move_to(point(bounds.left(), y));
                    pen.line_to(point(bounds.right(), y));
                    if let Ok(mark) = pen.build() {
                        window.paint_path(mark, p.hot);
                    }
                }
            },
        )
        .absolute()
        .size_full(),
    );
    if let Some(limit) = limit {
        let below = limit.limit < 16.0 || (dot >= 0.0 && dot < limit.limit + 14.0 && limit.limit < 84.0);
        plot = plot.child(
            div()
                .absolute()
                .debug_selector(|| "coolant-limit".into())
                .top(relative(limit.limit / 100.0))
                .mt(px(if below { 3.0 } else { -20.0 }))
                .max_w_full()
                .truncate()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(p.hot)
                .child(limit.limit_text.clone()),
        );
    }
    if (0.0..=100.0).contains(&dot) {
        let radius = weight * 2.0;
        plot = plot.child(
            div()
                .absolute()
                .right(px(-radius))
                .top(relative(dot / 100.0))
                .mt(px(-radius))
                .size(px(2.0 * radius))
                .rounded_full()
                .border_color(p.dock)
                .border_1()
                .bg(ink),
        );
    }
    plot
}
