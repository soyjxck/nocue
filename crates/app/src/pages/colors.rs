// SPDX-License-Identifier: GPL-3.0-or-later
//! The colour picker, shared by the lights and the pump screen.

use nocue_core::color::Rgb;
use nocue_window::{ColorData, MainWindow, Page, Swatch};
use slint::ComponentHandle;

use crate::{
    app::App,
    logic::colors::{self, Hsv, PRESETS},
    rows::Rows,
};

pub fn to_slint(color: Rgb) -> slint::Color {
    slint::Color::from_rgb_u8(color.r, color.g, color.b)
}

/// `spoken` says what the colour is for. Its everyday name and its code are added.
pub fn swatch(color: Rgb, label: &str, spoken: &str) -> Swatch {
    Swatch { color: to_slint(color), label: label.into(), spoken: format!("{spoken}: {}, {color}", colors::name(color)).into() }
}

/// Only has to be done once for each window.
pub fn show_presets(window: &MainWindow) {
    let presets = PRESETS.map(|c| Swatch { color: to_slint(c), label: "".into(), spoken: colors::name(c).into() });
    window.global::<ColorData>().set_presets(Rows::default().show(presets));
}

pub fn show_picker(window: &MainWindow, now: Hsv) {
    let data = window.global::<ColorData>();
    let color = Rgb::from(now);
    data.set_now(to_slint(color));
    data.set_pure_hue(to_slint(now.pure_hue()));
    data.set_hue(now.hue);
    data.set_strength(now.strength);
    data.set_brightness(now.brightness);
    data.set_code(color.to_string().into());
    data.set_spoken(format!("{:.0} percent strong, {:.0} percent bright", now.strength * 100.0, now.brightness * 100.0).into());
}

impl App {
    /// A step in the picker, on whichever page it is open.
    pub fn pick_color(&mut self, pick: impl FnOnce(Hsv) -> Hsv) {
        match self.open.as_ref().map(|open| open.shell.page) {
            Some(Page::Lighting) => self.lighting(|page, cx| page.pick(cx, pick)),
            Some(Page::Screen) => self.screen(|page, cx| page.pick(cx, pick)),
            Some(Page::Devices) => self.devices(|page, cx| page.pick(cx, pick)),
            _ => {}
        }
    }
}
