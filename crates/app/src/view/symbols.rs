// SPDX-License-Identifier: GPL-3.0-or-later
//! Native line symbols, drawn on a 20-unit grid.
use gpui::{LineCap, LineJoin, PathBuilder, PathStyle, Rgba, StrokeOptions, canvas, point, prelude::*, px};

fn commands(name: &str) -> &'static str {
    match name {
        "droplet" => "M10 1.8 C9 4.2 4 8.7 4 12.2 A6 6 0 0 0 16 12.2 C16 8.7 11 4.2 10 1.8 Z",
        "home" => "M3 9 L10 3.2 L17 9 M4.8 7.8 L4.8 16.6 L15.2 16.6 L15.2 7.8",
        "fan" => {
            "M10 8.3 A1.7 1.7 0 1 1 9.99 8.3 Z M9 8.6 C5.9 6.6 6.2 1.9 10.4 1.9 C14.2 1.9 14.3 5.8 11.3 8.9 M11.6 10.5 C14.9 8.8 19 11.9 16.9 15.5 C15 18.8 11.6 16.9 10.4 12.7 M8.8 11.3 C8.9 15 4.5 17.6 2.5 14 C0.7 10.7 3.9 8.7 8.1 9.7"
        }
        "light" => "M7.3 14.2 C7.3 12.4 5 11.2 5 8 A5 5 0 0 1 15 8 C15 11.2 12.7 12.4 12.7 14.2 Z M7.9 17.4 L12.1 17.4",
        "screen" => "M10 2.4 A7.6 7.6 0 1 1 9.99 2.4 Z M6.4 13 A4.7 4.7 0 1 1 13.6 13 M10 9.9 L12 7.7",
        "devices" => {
            "M6.2 5 L13.8 5 A1.2 1.2 0 0 1 15 6.2 L15 13.8 A1.2 1.2 0 0 1 13.8 15 L6.2 15 A1.2 1.2 0 0 1 5 13.8 L5 6.2 A1.2 1.2 0 0 1 6.2 5 Z M8 2.4 L8 5 M12 2.4 L12 5 M8 15 L8 17.6 M12 15 L12 17.6 M2.4 8 L5 8 M2.4 12 L5 12 M15 8 L17.6 8 M15 12 L17.6 12"
        }
        "moon" => "M16.6 11.9 A7.2 7.2 0 1 1 8.1 3.4 A5.8 5.8 0 0 0 16.6 11.9 Z",
        "clock" => "M10 2.6 A7.4 7.4 0 1 1 9.99 2.6 Z M10 5.8 L10 10 L13 11.8",
        "program" => {
            "M3.6 3.8 L16.4 3.8 A1.2 1.2 0 0 1 17.6 5 L17.6 15 A1.2 1.2 0 0 1 16.4 16.2 L3.6 16.2 A1.2 1.2 0 0 1 2.4 15 L2.4 5 A1.2 1.2 0 0 1 3.6 3.8 Z M2.6 7.4 L17.4 7.4"
        }
        "lock" => {
            "M5.4 9 L14.6 9 A1 1 0 0 1 15.6 10 L15.6 16.2 A1 1 0 0 1 14.6 17.2 L5.4 17.2 A1 1 0 0 1 4.4 16.2 L4.4 10 A1 1 0 0 1 5.4 9 Z M6.6 8.8 L6.6 6.2 A3.4 3.4 0 0 1 13.4 6.2 L13.4 8.8"
        }
        "monitor" => {
            "M3.4 3.6 L16.6 3.6 A1 1 0 0 1 17.6 4.6 L17.6 12.4 A1 1 0 0 1 16.6 13.4 L3.4 13.4 A1 1 0 0 1 2.4 12.4 L2.4 4.6 A1 1 0 0 1 3.4 3.6 Z M10 13.6 L10 16.6 M6.6 16.8 L13.4 16.8"
        }
        "scenes" => "M10 2.8 L17.4 6.8 L10 10.8 L2.6 6.8 Z M2.9 10.3 L10 14.1 L17.1 10.3 M2.9 13.7 L10 17.5 L17.1 13.7",
        "sensors" => "M2.4 11 L5.4 11 L7.6 5 L11 15.4 L13.2 9 L14.4 11 L17.6 11",
        "settings" => {
            "M2.8 6 L10.2 6 M14.2 6 L17.2 6 M12.2 4 A2 2 0 1 1 12.19 4 Z M2.8 14 L5.8 14 M9.8 14 L17.2 14 M7.8 12 A2 2 0 1 1 7.79 12 Z"
        }
        "more" => "M4.6 10 L4.7 10 M10 10 L10.1 10 M15.4 10 L15.5 10",
        "swap" | "reverse" => "M3.4 7 L16 7 M12.6 3.6 L16 7 L12.6 10.4 M16.6 13 L4 13 M7.4 9.6 L4 13 L7.4 16.4",
        "plus" | "add" => "M10 4 L10 16 M4 10 L16 10",
        "up" => "M5.5 12.2 L10 7.7 L14.5 12.2",
        "down" => "M5.5 7.8 L10 12.3 L14.5 7.8",
        "right" => "M7.8 5.5 L12.3 10 L7.8 14.5",
        "back" => "M9 4.6 L3.6 10 L9 15.4 M4 10 L16.6 10",
        "tick" => "M4.5 10.6 L8.3 14.3 L15.5 6.2",
        "cross" => "M5 5 L15 15 M15 5 L5 15",
        "minimise" => "M4 14 L16 14",
        "maximise" => "M4.5 4.5 L15.5 4.5 L15.5 15.5 L4.5 15.5 Z",
        "undo" => "M7 4 L3.4 7.6 L7 11.2 M3.8 7.6 L12 7.6 A4.4 4.4 0 0 1 12 16.4 L8 16.4",
        "copy" => {
            "M7.2 6 L15 6 A1.2 1.2 0 0 1 16.2 7.2 L16.2 15.8 A1.2 1.2 0 0 1 15 17 L7.2 17 A1.2 1.2 0 0 1 6 15.8 L6 7.2 A1.2 1.2 0 0 1 7.2 6 Z M3.4 13 L3.4 4.4 A1.2 1.2 0 0 1 4.6 3.2 L12.6 3.2"
        }
        "pen" | "rename" => {
            "M3.4 16.6 L4.2 12.9 L13.4 3.7 A1.7 1.7 0 0 1 15.8 3.7 L16.3 4.2 A1.7 1.7 0 0 1 16.3 6.6 L7.1 15.8 Z M12 5.2 L14.8 8"
        }
        "bin" | "delete" => {
            "M3.6 5.4 L16.4 5.4 M8 5.2 L8 3.2 L12 3.2 L12 5.2 M5.2 5.6 L6 16.8 L14 16.8 L14.8 5.6 M8.3 8.4 L8.6 14 M11.7 8.4 L11.4 14"
        }
        "sun" => {
            "M10 6.8 A3.2 3.2 0 1 1 9.99 6.8 Z M10 1.8 L10 3.6 M10 16.4 L10 18.2 M1.8 10 L3.6 10 M16.4 10 L18.2 10 M4.2 4.2 L5.5 5.5 M14.5 14.5 L15.8 15.8 M15.8 4.2 L14.5 5.5 M5.5 14.5 L4.2 15.8"
        }
        "picture" => {
            "M4.2 3.6 L15.8 3.6 A1.4 1.4 0 0 1 17.2 5 L17.2 15 A1.4 1.4 0 0 1 15.8 16.4 L4.2 16.4 A1.4 1.4 0 0 1 2.8 15 L2.8 5 A1.4 1.4 0 0 1 4.2 3.6 Z M3 13.6 L7.4 9.4 L11 12.8 L13.4 10.8 L17 14 M12.6 6.4 A1.1 1.1 0 1 1 12.59 6.4 Z"
        }
        "usual" => "M10 3.2 A6.8 6.8 0 1 1 4.1 6.6 M3.6 2.8 L4 6.9 L8.1 6.5",
        "power" => "M11 2.2 L4.6 11.2 L9.4 11.2 L8.6 17.8 L15.4 8.4 L10.4 8.4 Z",
        "memory" => {
            "M2.4 6 L17.6 6 L17.6 13.4 L2.4 13.4 Z M5.4 8.6 L5.4 10.8 M8.4 8.6 L8.4 10.8 M11.6 8.6 L11.6 10.8 M14.6 8.6 L14.6 10.8 M4.6 13.6 L4.6 15.4 M15.4 13.6 L15.4 15.4"
        }
        "strip" => {
            "M3.4 7.4 L16.6 7.4 A2.6 2.6 0 0 1 16.6 12.6 L3.4 12.6 A2.6 2.6 0 0 1 3.4 7.4 Z M5.4 10 L5.5 10 M8.5 10 L8.6 10 M11.5 10 L11.6 10 M14.6 10 L14.7 10"
        }
        "keyboard" => {
            "M3 5.4 L17 5.4 A1.2 1.2 0 0 1 18.2 6.6 L18.2 13.4 A1.2 1.2 0 0 1 17 14.6 L3 14.6 A1.2 1.2 0 0 1 1.8 13.4 L1.8 6.6 A1.2 1.2 0 0 1 3 5.4 Z M4.8 8.3 L4.9 8.3 M8.2 8.3 L8.3 8.3 M11.7 8.3 L11.8 8.3 M15.1 8.3 L15.2 8.3 M6.4 11.7 L13.6 11.7"
        }
        "mouse" => "M10 2.4 A4.7 4.7 0 0 1 14.7 7.1 L14.7 12.9 A4.7 4.7 0 0 1 5.3 12.9 L5.3 7.1 A4.7 4.7 0 0 1 10 2.4 Z M10 5.4 L10 8",
        "headset" => {
            "M3.6 12 L3.6 10 A6.4 6.4 0 0 1 16.4 10 L16.4 12 M3.6 11.2 L5.8 11.2 L5.8 16 L4.8 16 A1.2 1.2 0 0 1 3.6 14.8 Z M16.4 11.2 L14.2 11.2 L14.2 16 L15.2 16 A1.2 1.2 0 0 0 16.4 14.8 Z"
        }
        "plug" => "M7.2 2.6 L7.2 6.4 M12.8 2.6 L12.8 6.4 M5 6.6 L15 6.6 L15 9.6 A5 5 0 0 1 5 9.6 Z M10 14.8 L10 17.6",
        _ => "",
    }
}

pub(super) fn symbol_for(name: &'static str, color: Rgba, size: f32) -> impl IntoElement {
    stroke(name, color, size, 1.5)
}
pub(super) fn stroke(name: &'static str, color: Rgba, size: f32, weight: f32) -> impl IntoElement {
    use svgtypes::{SimplePathSegment::*, SimplifyingPathParser};
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = size / 20.;
            let mut path = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                line_width: weight * scale,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            }));
            let pos = |x: f64, y: f64| bounds.origin + point(px(x as f32 * scale), px(y as f32 * scale));
            for command in SimplifyingPathParser::from(commands(name)) {
                match command {
                    Ok(MoveTo { x, y }) => path.move_to(pos(x, y)),
                    Ok(LineTo { x, y }) => path.line_to(pos(x, y)),
                    Ok(CurveTo { x1, y1, x2, y2, x, y }) => path.cubic_bezier_to(pos(x, y), pos(x1, y1), pos(x2, y2)),
                    Ok(Quadratic { x1, y1, x, y }) => path.curve_to(pos(x, y), pos(x1, y1)),
                    Ok(ClosePath) => path.close(),
                    Err(_) => return,
                }
            }
            if let Ok(p) = path.build() {
                window.paint_path(p, color);
            }
        },
    )
    .size(px(size))
    .flex_none()
}
