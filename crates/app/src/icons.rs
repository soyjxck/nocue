// SPDX-License-Identifier: GPL-3.0-or-later
//! The app's own icons. They are kept as .ico files, which hold one PNG for each size.

use nocue_window::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::desktop::WindowId;

static APP: &[u8] = include_bytes!("../assets/noCUE.ico");
/// For a light taskbar and for a dark one, each without a warning and with one. The files are named after the colour of the mark in them.
#[cfg(any(windows, test))]
static TRAY: [[&[u8]; 2]; 2] = [
    [include_bytes!("../assets/tray-dark.ico"), include_bytes!("../assets/tray-dark-alert.ico")],
    [include_bytes!("../assets/tray-light.ico"), include_bytes!("../assets/tray-light-alert.ico")],
];

pub fn app(size: u32) -> Image {
    read(APP, size)
}

/// Set both window icons each time the app opens a window, including from the tray.
pub fn apply(window: WindowId) {
    #[cfg(windows)]
    crate::desktop::notification_icon::apply(window);
    #[cfg(target_os = "linux")]
    let _ = window;
}

/// Light on a dark taskbar and dark on a light one, with a mark when something is wrong.
#[cfg(any(windows, test))]
pub fn tray(on_dark: bool, is_alert: bool, size: u32) -> Image {
    read(TRAY[usize::from(on_dark)][usize::from(is_alert)], size)
}

fn read(icon: &[u8], size: u32) -> Image {
    find(icon, size).and_then(decode).unwrap_or_default()
}

/// The PNG of this size, or the next larger one, or the largest there is.
fn find(icon: &[u8], size: u32) -> Option<&[u8]> {
    let number = |at: usize, bytes: usize| {
        let bytes = icon.get(at..at.checked_add(bytes)?)?;
        Some(bytes.iter().rev().fold(0usize, |all, byte| all << 8 | usize::from(*byte)))
    };
    let count = number(4, 2)?;
    let entries = (0..count).filter_map(|i| {
        let entry = 6 + i * 16;
        // One byte is too small for 256, which is written as 0.
        let width = match number(entry, 1)? {
            0 => 256,
            width => width as u32,
        };
        Some((width, icon.get(number(entry + 12, 4)?..)?.get(..number(entry + 8, 4)?)?))
    });
    entries.min_by_key(|(width, _)| if *width >= size { (0, *width) } else { (1, u32::MAX - *width) }).map(|(_, png)| png)
}

fn decode(file: &[u8]) -> Option<Image> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(file)).read_info().ok()?;
    let (width, height) = reader.info().size();
    if !(1..=256).contains(&width) || height != width || reader.output_color_type() != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return None;
    }
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    reader.next_frame(buffer.make_mut_bytes()).ok()?;
    Some(Image::from_rgba8(buffer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_a_picture_for_every_scale() {
        for size in [16, 20, 24, 28, 32, 36, 40, 48, 56, 64] {
            assert!(app(size).size().width >= size);
            for (dark, alert) in [(false, false), (false, true), (true, false), (true, true)] {
                let icon = tray(dark, alert, size).size();
                assert_eq!((icon.width, icon.height), (size, size));
            }
        }
        assert_eq!(app(20).size().width, 20, "the exact size when there is one");
        assert_eq!(app(256).size().width, 256);
    }

    #[test]
    fn the_tray_icon_stands_out_from_the_taskbar() {
        for (on_dark, alert) in [(false, false), (false, true), (true, false), (true, true)] {
            let pixels = tray(on_dark, alert, 32).to_rgba8().expect("made from pixels");
            // The mark itself is grey, and a warning has a colour.
            let mark = pixels.as_slice().iter().filter(|p| p.a == 255 && p.r == p.g && p.g == p.b);
            let (count, light) = mark.fold((0, 0), |(count, light), p| (count + 1, light + i32::from(p.r > 200)));
            assert!(count > 100 && light == if on_dark { count } else { 0 }, "{on_dark} {alert}: {light} of {count}");
            assert_eq!(pixels.as_slice().iter().any(|p| p.a == 255 && p.r > 200 && p.b < 60), alert);
        }
    }

    #[test]
    fn a_damaged_icon_is_only_missing() {
        for damaged in [&APP[..0], &APP[..5], &APP[..30], &APP[..200]] {
            assert_eq!(read(damaged, 32).size().width, 0);
        }
    }
}
