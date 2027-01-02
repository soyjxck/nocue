// SPDX-License-Identifier: GPL-3.0-or-later
//! The two refraction scales used by the Hibiki desktop client. Broad panes
//! diffuse the backdrop. A selected control bends just the light at its edge.

use crate::System;
use gpui::{BoxShadow, LiquidGlass, Refraction, Rgba, Styled, linear_color_stop, linear_gradient, px, rgb, rgba};

#[derive(Clone, Copy)]
pub(super) struct Glass {
    pub dark: bool,
}

impl Glass {
    pub fn new(system: &System) -> Option<Self> {
        (system.get_glass() && !system.get_contrast()).then(|| Self { dark: system.get_dark() })
    }

    pub fn tint(self, dark: u32, light: u32) -> Rgba {
        rgba(if self.dark { dark } else { light })
    }

    pub fn accent(self) -> Rgba {
        rgb(if self.dark { 0xff95a6 } else { 0xac1953 })
    }

    pub fn pane<T: Styled>(self, el: T) -> T {
        self.lens(el, false, self.tint(0x22223173, 0xffffff53), self.tint(0x14142569, 0xffffff32))
    }

    pub fn bar<T: Styled>(self, el: T) -> T {
        self.lens(el, false, self.tint(0xffffff1a, 0xffffff6b), self.tint(0x271d3454, 0xffffff27))
    }

    pub fn selection<T: Styled>(self, el: T) -> T {
        self.lens(el, true, self.tint(0xffffff2e, 0xffffffa6), self.tint(0xffffff17, 0xffffff50))
    }

    fn lens<T: Styled>(self, el: T, small: bool, top: Rgba, bottom: Rgba) -> T {
        let material = if small {
            LiquidGlass {
                refraction: Refraction { displacement: 15., rim_width: 18., blur_radius: 2.5, dispersion: 0.15 },
                highlight: 0.96,
                ..Default::default()
            }
        } else {
            LiquidGlass {
                refraction: Refraction { displacement: 22., rim_width: 16., blur_radius: 11., dispersion: 0.055 },
                highlight: 1.,
                light_angle: -2.12,
                ..Default::default()
            }
        };
        let shadow = if small { 3. } else { 5. };
        el.liquid_glass(material).bg(linear_gradient(180., linear_color_stop(top, 0.), linear_color_stop(bottom, 1.))).shadow(vec![
            BoxShadow::new(px(0.), px(1.), self.tint(0xffffff42, 0xffffffc9).into()).blur_radius(px(1.3)).inset(),
            BoxShadow::new(px(0.), px(-1.), self.tint(0xffffff23, 0xffffff89).into()).blur_radius(px(1.8)).inset(),
            BoxShadow::new(px(0.), px(shadow), self.tint(0x06041138, 0x2335651f).into()).blur_radius(px(shadow * 3.)),
        ])
    }
}
