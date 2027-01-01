// SPDX-License-Identifier: GPL-3.0-or-later
//! NEXUS status page. Keep positions stable even when a sensor goes missing.
use super::{
    font::glyph,
    layout::{Cell, Page},
    widgets::{Tile, tile},
};
use nocue_core::{screen::WallClock, sensor::SensorSnapshot};
use std::{collections::VecDeque, time::Duration};

pub(super) const WIDTH: usize = 640;
pub(super) const HEIGHT: usize = 48;

type Color = [u8; 4];
const BACKGROUND: Color = [9, 15, 26, 255];
const RULE: Color = [40, 55, 76, 255];
const INK: Color = [245, 248, 255, 255];
const MISSING: Color = [128, 145, 164, 255];

const SAMPLES: usize = 60;

#[derive(Default)]
pub(super) struct History {
    last: Option<Duration>,
    tiles: [VecDeque<f64>; 6],
}

impl History {
    fn begin(&mut self, at: Duration) {
        if let Some(last) = self.last.replace(at) {
            for points in &mut self.tiles {
                if at == last {
                    points.pop_back();
                } else if at < last || at.saturating_sub(last) > Duration::from_secs(3) {
                    points.clear();
                }
            }
        }
    }
}

// Labels are printable ASCII. Page long ones every three seconds rather than losing their ends.
fn caption(text: &str, width: usize, second: u8) -> &str {
    let fit = ((width + 1) / 6).max(1);
    if text.len() <= fit {
        return text;
    }
    let pages = text.len().div_ceil(fit);
    let start = usize::from(second / 3) % pages * fit;
    text.get(start..(start + fit).min(text.len())).unwrap_or_default()
}

pub(super) fn draw(sample: &SensorSnapshot, clock: WallClock, fahrenheit: bool, page: &Page, history: &mut History) -> Vec<u8> {
    let mut frame = Canvas(BACKGROUND.repeat(WIDTH * HEIGHT));
    let charts = page.selected == "custom" && page.history;
    if charts {
        history.begin(sample.at);
    }
    let mut left = 0;
    for (index, (Cell { kind, label, accent, right }, points)) in page.cells().zip(&mut history.tiles).enumerate() {
        let width = right - left;
        let accent = [accent.r, accent.g, accent.b, 255];
        if left != 0 {
            frame.rect(left, 6, 1, 36, RULE);
        }
        if kind == "button" || kind.starts_with(|c: char| c.is_ascii_uppercase()) {
            let color = if page.touch { accent } else { MISSING };
            let title = if !label.is_empty() {
                label
            } else if kind == "button" {
                "BUTTON"
            } else {
                kind
            };
            frame.rect(left + 5, 4, width - 10, 40, [21, 33, 51, 255]);
            frame.rect(left + 5, 4, width - 10, 2, color);
            frame.text(left, width, 12, caption(title, width - 10, clock.second), 2, color);
            frame.text(left, width, 32, &format!("TILE {}", index + 1), 1, INK);
        } else if kind != "blank" {
            let Tile { name, value, percent, reading } = tile(kind, sample, clock, fahrenheit);
            let title = if label.is_empty() { &name } else { label };
            frame.text(left, width, 3, caption(title, width - 2, clock.second), 2, accent);
            let mut text = value.as_deref().unwrap_or("--");
            // Keep hours and minutes (or day and month) even in the narrowest weighted slot.
            if width < 47 && matches!(kind, "date" | "time") {
                text = text.get(..5).unwrap_or(text);
            }
            let color = if value.is_some() { INK } else { MISSING };
            if charts && let Some(number) = reading {
                if points.len() >= SAMPLES {
                    points.pop_front();
                }
                points.push_back(number);
                frame.text(left, width, 19, text, 2, color);
                frame.chart(left + 4, width - 8, points, accent);
            } else {
                points.clear();
                frame.text(left, width, 22, text, 3, color);
                if let Some(p) = percent {
                    let track = width - 16;
                    frame.rect(left + 8, HEIGHT - 2, track, 2, RULE);
                    frame.rect(left + 8, HEIGHT - 2, track * usize::from(p) / 100, 2, accent);
                }
            }
        }
        left = right;
    }
    frame.finish(page.brightness)
}

struct Canvas(Vec<u8>);

impl Canvas {
    fn finish(mut self, brightness: u8) -> Vec<u8> {
        if brightness < 100 {
            for [r, g, b, _] in self.0.as_chunks_mut::<4>().0 {
                for channel in [r, g, b] {
                    *channel = ((u16::from(*channel) * u16::from(brightness) + 50) / 100) as u8;
                }
            }
        }
        self.0
    }

    fn chart(&mut self, left: usize, width: usize, points: &VecDeque<f64>, color: Color) {
        // Only finite, range-checked readings reach the chart. Newest on the right.
        let low = points.iter().copied().fold(f64::INFINITY, f64::min);
        let high = points.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        self.rect(left, 46, width, 1, RULE);
        for (i, value) in points.iter().rev().enumerate() {
            let height = 2 + ((value - low) * 10. / (high - low).max(1.)).round() as usize;
            // Round up so the newest reading always occupies a pixel, even on a narrow tile.
            let x = width - ((i + 1) * width).div_ceil(SAMPLES);
            let end = width - (i * width).div_ceil(SAMPLES);
            self.rect(left + x, 47 - height, end - x, height, color);
        }
    }

    fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: Color) {
        for row in y..y + h {
            let start = (row * WIDTH + x) * 4;
            self.0[start..start + w * 4].as_chunks_mut::<4>().0.fill(color);
        }
    }

    fn text(&mut self, left: usize, width: usize, y: usize, text: &str, scale: usize, color: Color) {
        let columns = (text.chars().count() * 6).saturating_sub(1);
        if columns == 0 || columns > width {
            return;
        }
        let dx = scale.min(width / columns);
        let mut x = left + (width - columns * dx) / 2;
        for ch in text.chars() {
            for (row, bits) in glyph(ch).into_iter().enumerate() {
                for col in 0..5 {
                    if bits & (16 >> col) != 0 {
                        self.rect(x + col * dx, y + row * scale, dx, scale, color);
                    }
                }
            }
            x += 6 * dx;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocue_core::sensor::ids;

    #[test]
    fn chart_samples_are_bounded_and_clear_on_a_gap_or_missing_reading() {
        let mut page = Page::default();
        page.selected = "custom";
        page.history = true;
        let mut history = History::default();
        let mut sample = SensorSnapshot::default();
        let render = |history: &mut History, sample: &SensorSnapshot| draw(sample, WallClock::default(), false, &page, history);
        for n in 0..65 {
            sample.at = Duration::from_secs(n);
            sample.values.insert(ids::CPU_TEMPERATURE.into(), n as f64);
            render(&mut history, &sample);
        }
        let graph = render(&mut history, &sample);
        assert_eq!(history.tiles[0].len(), SAMPLES);
        assert_eq!(history.tiles[0].front(), Some(&5.));
        assert_eq!(history.tiles[0].back(), Some(&64.));
        assert!(history.tiles[1].is_empty());
        sample.at += Duration::from_secs(4);
        assert!(graph != render(&mut history, &sample));
        assert_eq!(history.tiles[0].len(), 1);
        sample.at += Duration::from_secs(1);
        sample.values.clear();
        render(&mut history, &sample);
        assert!(history.tiles[0].is_empty());
    }

    #[test]
    fn the_narrowest_chart_still_shows_the_latest_reading() {
        let mut frame = Canvas(BACKGROUND.repeat(WIDTH * HEIGHT));
        frame.chart(4, 32, &VecDeque::from([20., 30.]), INK);
        assert_eq!(frame.0.as_chunks::<4>().0[35 * WIDTH + 35], INK);
        assert_eq!(frame.0.as_chunks::<4>().0[35 * WIDTH + 36], BACKGROUND);
    }

    #[test]
    fn long_titles_page_through_the_entire_label_in_a_narrow_tile() {
        let title = "0123456789abcdef0123456789abcdef";
        let parts: String = (0..6).map(|part| caption(title, 38, part * 3)).collect();
        assert_eq!(parts, title);
        assert_eq!(caption(title, 38, 18), "012345");
        assert_eq!(caption(title, 210, 12), title);
    }

    #[test]
    fn missing_values_are_distinct_from_real_zeroes() {
        let mut sample = SensorSnapshot::default();
        let render = |sample: &SensorSnapshot| draw(sample, WallClock::default(), false, &Page::default(), &mut History::default());
        let blank = render(&sample);
        for id in [ids::GPU_LOAD, ids::CPU_TEMPERATURE, ids::COOLANT, ids::PUMP_RPM, ids::MEMORY_LOAD] {
            for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e99] {
                sample.values.insert(id.into(), bad);
                assert!(render(&sample) == blank);
            }
            sample.values.insert(id.into(), 0.);
            assert!(render(&sample) != blank);
            sample.values.clear();
        }
    }
}
