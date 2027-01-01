// SPDX-License-Identifier: GPL-3.0-or-later
// OpenRGB, Controllers/CorsairPeripheralController (Adam Honse, GPL-2.0-or-later).
// Addresses from CorsairPeripheralController.cpp keys*, st100 and RGBController_CorsairPeripheral.cpp matrix_map*.
// Mouse zones from OpenLinkHub (GPL-3.0-or-later) src/devices/<model>/<model>.go saveDeviceProfile and writeColor.
// K63, SABRE and KATAR LED indices from ckb-next src/daemon/{keymap.c,keymap_patch.c,led.c}
// and src/gui/keymap.cpp (GPL-2.0-only, facts only).
use crate::model::{Block, Format, Keyboard, Layout, Model, MouseKind};
use nocue_core::device::{LedShape, LedZone, Place};

#[derive(Default)]
pub(crate) struct Map {
    pub zones: Vec<LedZone>,
    pub slots: Vec<u8>,
}

impl Map {
    pub fn new(model: Model, iso: bool) -> Self {
        use Format::*;
        use LedShape::*;
        let mut map = Self::default();
        match model.format {
            Unlit => {}
            Mat => map.add("edge", "Edge", Strip, (0..15).rev(), vec![]),
            Stand => {
                map.add("base", "Base", Ring, [0, 1, 2, 3, 5, 6, 7, 8], vec![]);
                map.add("logo", "Logo", Dot, [4], vec![]);
            }
            ThreeZones => map.add("keys", "Keys", Strip, 0..3, vec![]),
            Full(layout) | Limited(layout) | Red(layout) => map.keys(layout, iso, model.block == Block::KeyboardControls(Keyboard::K68)),
            Mouse(kind) => map.mouse(kind),
        }
        map
    }

    fn add(&mut self, id: &str, name: &str, shape: LedShape, slots: impl IntoIterator<Item = u8>, places: Vec<Place>) {
        let offset = self.slots.len();
        self.slots.extend(slots);
        self.zones.push(LedZone { id: id.into(), name: name.into(), shape, offset, count: self.slots.len() - offset, places });
    }

    fn mouse(&mut self, kind: MouseKind) {
        use MouseKind::*;
        let zones: &[(u8, &str)] = match kind {
            Glaive | GlaivePro => &[(1, "Front"), (2, "Logo"), (6, "Side")],
            M65Pro => &[(1, "Front"), (2, "Logo"), (3, "DPI")],
            M65Elite => &[(2, "Logo"), (3, "DPI"), (4, "Wheel")],
            Scimitar | ScimitarElite => &[(1, "Front"), (2, "Logo"), (3, "DPI"), (4, "Wheel"), (5, "Side")],
            Nightsword => &[(1, "Front"), (2, "Logo"), (4, "Wheel"), (6, "Rear")],
            Ironclaw => &[(2, "Logo"), (4, "Wheel")],
            HarpoonPro => &[(3, "Logo")],
            DarkCore { .. } => return,
            EarlySabre => &[(1, "Front"), (2, "Logo"), (3, "DPI"), (4, "Wheel")],
            Sabre => &[(1, "Underglow"), (2, "Logo"), (3, "DPI"), (4, "Wheel")],
            Katar => &[(1, "Logo")],
            Generic => {
                self.add("lights", "Lights", LedShape::Strip, 0..15, vec![]);
                return;
            }
        };
        for &(slot, name) in zones {
            self.add(&name.to_ascii_lowercase(), name, LedShape::Dot, [slot], vec![]);
        }
    }

    fn keys(&mut self, layout: Layout, iso: bool, k68: bool) {
        use Layout::*;
        let strafe = layout == Strafe;
        let left = match layout {
            K95 => 300,
            Platinum => 100,
            _ => 0,
        };
        let mut places = Vec::new();
        let mut slots = Vec::new();
        let mut key = |slot, x, y, width, height| {
            slots.push(slot);
            places.push(Place { x, y, width, height });
        };
        let controls = matches!(layout, Mk2 | Platinum);
        let brightness = left
            + if controls {
                300
            } else if layout == K63 {
                1250
            } else {
                1550
            };
        key(137, brightness, 0, 100, 100);
        key(8, brightness + 100, 0, 100, 100);
        if controls {
            key(125, brightness - 100, 0, 100, 100);
        }
        if layout == K95 {
            for (i, slot) in [11, 23, 35, 47].into_iter().enumerate() {
                key(slot, left + i as u16 * 100, 0, 100, 100);
            }
        }
        if !strafe {
            key(20, left + if matches!(layout, Compact | K63) { 1450 } else { 1875 }, 0, 100, 100);
        }
        if layout == Compact {
            key(32, 1750, 0, 100, 100);
            key(44, 1850, 0, 100, 100);
        }
        if layout == K63 {
            for (i, slot) in [32, 44, 56, 68].into_iter().enumerate() {
                key(slot, i as u16 * 100, 0, 100, 100);
            }
            key(142, 1550, 0, 100, 100);
            key(130, 1650, 0, 100, 100);
        }
        // OLH database/keyboard/k68rgb.json. Two illuminated buttons instead of a wheel.
        if k68 {
            key(142, 1975, 0, 100, 100);
            key(130, 2075, 0, 100, 100);
        }
        // The two ISO positions are separate addresses. Do not display them as ANSI keys.
        for (row, line) in ROWS.iter().enumerate() {
            let y = 125 + row as u16 * 100;
            for col in 0..usize::from(left / 100) {
                key(MACROS[row * usize::from(left / 100) + col], col as u16 * 100, y, 100, 100);
            }
            let mut x = left;
            for &slot in *line {
                if !iso && matches!(slot, 16 | 114) {
                    continue;
                }
                if iso && slot == 102 {
                    continue;
                }
                let width = match slot {
                    31 | 129 => 200,
                    2 | 102 => 150,
                    3 => 175,
                    4 if !iso => 225,
                    4 => 125,
                    79 => 275,
                    126 if !iso => 225,
                    126 => 125,
                    5 | 91 => 150,
                    17 | 113 => 100,
                    29 | 89 | 101 => 125,
                    53 => 650,
                    _ => 100,
                };
                if iso && slot == 126 {
                    key(slot, x, y - 100, width, 200);
                } else {
                    key(slot, x, y, width, 100);
                }
                x += width;
                if row == 0 {
                    x += match slot {
                        0 => 100,
                        48 | 96 => 50,
                        _ => 0,
                    };
                }
            }
            let nav = left + 1550;
            for (col, &slot) in NAV[row].iter().enumerate() {
                if slot != NONE {
                    key(slot, nav + 100 * col as u16, y, 100, 100);
                }
            }
            if !matches!(layout, Compact | K63) && !(strafe && row == 0) {
                for (col, &slot) in PAD[row].iter().enumerate() {
                    if slot != NONE {
                        key(
                            slot,
                            left + 1875 + 100 * col as u16,
                            y,
                            if slot == 129 { 200 } else { 100 },
                            if matches!(slot, 128 | 140) { 200 } else { 100 },
                        );
                    }
                }
            }
        }
        self.add("keys", "Keys", LedShape::Field, slots, places);
        if layout == Mk2 {
            self.add("logo", "Logo", LedShape::Dot, [47, 59], vec![]);
        }
        if layout == Platinum {
            self.add(
                "edge",
                "Top edge",
                LedShape::Strip,
                [144, 145, 146, 158, 160, 147, 148, 149, 150, 151, 152, 153, 154, 155, 159, 162, 161, 156, 157],
                vec![],
            );
        }
    }
}

pub(crate) const MACROS: [u8; 18] = [10, 22, 34, 46, 58, 70, 82, 94, 106, 118, 59, 71, 83, 95, 107, 119, 131, 143];
const NONE: u8 = 255;
const ROWS: [&[u8]; 6] = [
    &[0, 12, 24, 36, 48, 60, 72, 84, 96, 108, 120, 132, 6],
    &[1, 13, 25, 37, 49, 61, 73, 85, 97, 109, 121, 133, 7, 31],
    &[2, 14, 26, 38, 50, 62, 74, 86, 98, 110, 122, 134, 90, 102],
    &[3, 15, 27, 39, 51, 63, 75, 87, 99, 111, 123, 135, 114, 126],
    &[4, 16, 28, 40, 52, 64, 76, 88, 100, 112, 124, 136, 79],
    &[5, 17, 29, 53, 89, 101, 113, 91],
];
const NAV: [[u8; 3]; 6] = [[18, 30, 42], [54, 66, 78], [43, 55, 67], [NONE; 3], [NONE, 103, NONE], [115, 127, 139]];
const PAD: [[u8; 4]; 6] =
    [[32, 44, 56, 68], [80, 92, 104, 116], [9, 21, 33, 128], [57, 69, 81, NONE], [93, 105, 117, 140], [129, NONE, 141, NONE]];
