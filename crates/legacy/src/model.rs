// SPDX-License-Identifier: GPL-3.0-or-later
// OpenRGB Controllers/CorsairPeripheralController/{CorsairPeripheralControllerDetect,CorsairPeripheralController}.cpp
// DetectCorsairPeripheralControllers, ReadFirmwareInfo, SwitchMode (GPL-2.0-or-later).
// OpenLinkHub src/devices/<model>/<model>.go, Init and saveDeviceProfile (GPL-3.0-or-later).
// USB IDs, colour formats and adjustable polling from ckb-next src/daemon/{usb.h,usb.c,device_mouse.c}
// (GPL-2.0-only, protocol facts only). Its older K65, K70, K90, K95 and M95 use vendor control
// transfers, not HID reports. The Vengeance K60 and Raptor K50 have no verified command set here.
use Block::*;
use Format::*;
use Layout::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Block {
    Ready,
    KeyboardControls(Keyboard),
    OptionalKeyboard(Keyboard),
    MouseButtons,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keyboard {
    K55,
    K65,
    K68,
    K70,
    Lux,
    K95,
    Strafe,
    Rapid,
    Mk2,
    Platinum,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Standard,
    Compact,
    K63,
    RapidRed,
    Lux,
    Strafe,
    Mk2,
    K95,
    Platinum,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Mat,
    Stand,
    Unlit,
    ThreeZones,
    Full(Layout),
    Limited(Layout),
    Red(Layout),
    Mouse(MouseKind),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MouseKind {
    Glaive,
    GlaivePro,
    HarpoonPro,
    Ironclaw,
    M65Pro,
    M65Elite,
    Nightsword,
    Scimitar,
    ScimitarElite,
    DarkCore { radio: bool },
    EarlySabre,
    Katar,
    Sabre,
    Generic,
}

#[derive(Clone, Copy)]
pub(crate) struct Model {
    pub pid: u16,
    pub name: &'static str,
    pub format: Format,
    pub block: Block,
    pub polling: bool,
    pub dpi: Option<(u16, u16)>,
}
impl Model {
    pub fn has_controls(self) -> bool {
        matches!(self.block, KeyboardControls(_) | OptionalKeyboard(_) | MouseButtons)
    }
    pub fn keyboard(self) -> Option<Keyboard> {
        match self.block {
            KeyboardControls(kb) | OptionalKeyboard(kb) => Some(kb),
            _ => None,
        }
    }
    pub fn class(self) -> u8 {
        match self.format {
            Mat | Stand => 0xc2,
            Mouse(_) => 0xc1,
            _ => 0xc0,
        }
    }
    pub fn dark_core(self) -> bool {
        matches!(self.format, Mouse(DarkCore { .. }))
    }
    pub fn monochrome(self) -> bool {
        matches!(self.format, Red(_) | Limited(Strafe) | Mouse(Katar))
    }
    pub fn receiver(self) -> bool {
        matches!(self.format, Mouse(DarkCore { radio: true }))
    }
    pub fn interface(self) -> u8 {
        u8::from(self.class() != 0xc2)
    }
}

const fn row(pid: u16, name: &'static str, format: Format, block: Block, polling: bool) -> Model {
    Model { pid, name, format, block, polling, dpi: None }
}
const fn mouse(pid: u16, name: &'static str, kind: MouseKind, dpi: Option<(u16, u16)>) -> Model {
    Model {
        dpi,
        ..row(
            pid,
            name,
            Mouse(kind),
            match kind {
                // OpenRGB LightingControl only takes the LEDs. The separate SpecialFunctionControl
                // command that hands DPI and sniper buttons to the host is never sent for these mice.
                Generic | Sabre | EarlySabre | Katar => Ready,
                _ => MouseButtons,
            },
            !matches!(kind, DarkCore { radio: true }),
        )
    }
}

use MouseKind::*;
// KeyboardControls and MouseButtons also require a separate, unambiguous vendor input collection.
// OpenRGB ReadFirmwareInfo selects the ordinary 144-address lighting path for the two
// red K68s and 1B82. Only the RGB K68 and original Platinum use the special key setup.
pub(crate) const MODELS: &[Model] = &[
    row(0x1b3b, "MM800 RGB POLARIS", Mat, Ready, false),
    row(0x0a34, "ST100 RGB", Stand, Ready, false),
    row(0x1b3d, "K55 RGB", ThreeZones, KeyboardControls(Keyboard::K55), false),
    row(0x1b40, "K63", Red(K63), Ready, true),
    row(0x1b17, "K65 RGB", Limited(Compact), OptionalKeyboard(Keyboard::K65), false),
    row(0x1b37, "K65 LUX RGB", Full(Compact), Ready, false),
    row(0x1b39, "K65 RGB RAPIDFIRE", Full(Compact), OptionalKeyboard(Keyboard::K65), false),
    row(0x1b4f, "K68 RGB", Full(Standard), KeyboardControls(Keyboard::K68), true),
    row(0x1b3f, "K68 (red)", Red(Standard), Ready, true),
    row(0x1ba5, "K68 (red, SHADOW)", Red(Standard), Ready, false),
    row(0x1b36, "K70 LUX", Red(Lux), OptionalKeyboard(Keyboard::Lux), true),
    row(0x1b33, "K70 LUX RGB", Full(Lux), OptionalKeyboard(Keyboard::Lux), true),
    row(0x1b13, "K70 RGB", Limited(Standard), OptionalKeyboard(Keyboard::K70), true),
    // OpenRGB registers the optomechanical model on FFC2. The FF42 collection belongs to Bragi.
    row(0x1bc6, "K70 RGB PRO Optomechanical", Full(Standard), Ready, false),
    row(0x1b38, "K70 RGB RAPIDFIRE", Full(Standard), KeyboardControls(Keyboard::Rapid), true),
    row(0x1b3a, "K70 RAPIDFIRE (red)", Red(RapidRed), Ready, false),
    row(0x1b49, "K70 RGB MK.2", Full(Mk2), KeyboardControls(Keyboard::Mk2), true),
    row(0x1b55, "K70 RGB MK.2 LOW PROFILE", Full(Mk2), KeyboardControls(Keyboard::Mk2), true),
    row(0x1b6b, "K70 RGB MK.2 SE", Full(Mk2), KeyboardControls(Keyboard::Mk2), true),
    row(0x1b11, "K95 RGB", Limited(K95), OptionalKeyboard(Keyboard::K95), true),
    row(0x1b2d, "K95 RGB PLATINUM", Full(Platinum), KeyboardControls(Keyboard::Platinum), true),
    row(0x1b82, "K95 RGB PLATINUM SE", Full(Standard), Ready, false),
    row(0x1b20, "STRAFE RGB", Full(Strafe), OptionalKeyboard(Keyboard::Strafe), true),
    row(0x1b15, "STRAFE (red, first version)", Limited(Strafe), Ready, true),
    row(0x1b44, "STRAFE (red)", Red(Strafe), Ready, true),
    row(0x1b48, "STRAFE RGB MK.2", Full(Mk2), KeyboardControls(Keyboard::Mk2), true),
    mouse(0x1b34, "GLAIVE RGB", Glaive, Some((100, 16000))),
    mouse(0x1b74, "GLAIVE RGB PRO", GlaivePro, Some((100, 18000))),
    mouse(0x1b3c, "HARPOON RGB", Generic, None),
    mouse(0x1b75, "HARPOON RGB PRO", HarpoonPro, Some((200, 12000))),
    mouse(0x1b5d, "IRONCLAW RGB", Ironclaw, Some((200, 18000))),
    mouse(0x1b22, "KATAR", Katar, None),
    mouse(0x1b12, "M65 RGB", Generic, None),
    mouse(0x1b2e, "M65 PRO RGB", M65Pro, Some((100, 12000))),
    mouse(0x1b5a, "M65 RGB ELITE", M65Elite, Some((100, 18000))),
    mouse(0x1b5c, "NIGHTSWORD RGB", Nightsword, Some((100, 18000))),
    mouse(0x1b14, "SABRE RGB OPTICAL (first version)", EarlySabre, None),
    mouse(0x1b19, "SABRE RGB LASER", EarlySabre, None),
    mouse(0x1b2f, "SABRE RGB", Sabre, None),
    mouse(0x1b32, "SABRE RGB OPTICAL", Sabre, None),
    mouse(0x1b1e, "SCIMITAR RGB", Scimitar, Some((100, 12000))),
    mouse(0x1b3e, "SCIMITAR PRO RGB", Scimitar, Some((100, 16000))),
    mouse(0x1b8b, "SCIMITAR RGB ELITE", ScimitarElite, Some((100, 18000))),
];

// These have a settings job instead of a lighting job. K66 has no backlight.
// DARK CORE SE has documented buttons, but 07 AA may replace an onboard effect.
pub(crate) const SETTINGS: &[Model] = &[
    row(0x1b41, "K66", Unlit, Ready, true),
    mouse(0x1b4b, "DARK CORE RGB SE", DarkCore { radio: false }, Some((100, 16000))),
    mouse(0x1b51, "DARK CORE RGB SE receiver", DarkCore { radio: true }, Some((100, 16000))),
];
