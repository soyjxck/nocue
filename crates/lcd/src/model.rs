// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from OpenLinkHub, src/devices, by Nikola Jurkovic, GPL-3.0-or-later: https://github.com/jurkovic-nikola/OpenLinkHub
//! What differs between the screens. The comment above each entry names the files it comes from.

pub struct Model {
    pub product: u16,
    pub name: &'static str,
    /// The third byte of every packet of a picture. iCUE leaves there whatever was in its memory, so it hardly matters. These are the ones
    /// that are known to work.
    pub mark: u8,
    pub brightness: Brightness,
    /// Whether it answers when it is asked for its firmware.
    pub tells_firmware: bool,
    /// The name of the water block it belongs to, if that has lights and a thermometer on the same connection.
    pub block: Option<&'static str>,
    /// Somebody has seen it work with noCUE.
    pub is_tested: bool,
}

const USUAL: Model =
    Model { product: 0, name: "", mark: 0, brightness: Brightness::Unknown, tells_firmware: false, block: None, is_tested: false };

pub const MODELS: [Model; 7] = [
    // cc/cc.go: getDeviceLcd, transferToLcd, setLcdBrightness, setLcdRotation, Stop.
    Model { product: 0x0C39, name: "Elite LCD screen", brightness: Brightness::Factors, is_tested: true, ..USUAL },
    Model { product: 0x0C33, name: "Elite LCD screen", brightness: Brightness::Factors, ..USUAL },
    // lcd/lcd.go: loadLcdDevices. lsh/lsh.go: transferToLcd, setLcdBrightness, setLcdRotation, Stop. They hang on a LINK hub, but each has a
    // USB connection of its own. For 0C4E there is also a recording of what iCUE sends, with firmware 0.1.0.21, which agrees and adds the
    // firmware: docs of https://github.com/kodiakdirus/OpenLinkHub.
    Model { product: 0x0C4E, name: "iCUE LINK LCD screen", mark: 1, brightness: Brightness::Percent, tells_firmware: true, ..USUAL },
    Model { product: 0x0C43, name: "XD5/XD6 Elite LCD screen", mark: 1, brightness: Brightness::Percent, ..USUAL },
    // xc7/xc7.go: getDeviceFirmware, getTemperatureProbeData, transfer, setLcdRotation, Stop. It knows no command for the brightness.
    Model { product: 0x0C42, name: "XC7 Elite LCD screen", tells_firmware: true, block: Some("XC7 Elite LCD water block"), ..USUAL },
    // nautilusLcd/nautilusLcd.go: getDeviceFirmware, transfer, setLcdBrightness, setLcdRotation, Stop.
    Model { product: 0x0C55, name: "NAUTILUS LCD screen", brightness: Brightness::PercentFrom33, tells_firmware: true, ..USUAL },
    Model { product: 0x0C57, name: "NAUTILUS LCD screen", brightness: Brightness::PercentFrom33, tells_firmware: true, ..USUAL },
];

/// How a screen counts its brightness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brightness {
    /// The reference offers 1 (off), 4 (33%), 16 (66%) and 64 (100%): what looks like an equal step is an equal factor.
    Factors,
    /// iCUE was seen sending any number from 0 to 100.
    Percent,
    /// The reference sends 33 or more, or 0 for off. Nobody knows whether less would show anything.
    PercentFrom33,
    Unknown,
}

impl Brightness {
    /// What to send for 0 to 100 percent.
    pub fn value(self, percent: u8) -> Option<u8> {
        match self {
            Self::Factors => Some(64f64.powf(f64::from(percent) / 100.0).round() as u8),
            Self::Percent => Some(percent),
            Self::PercentFrom33 => Some(if percent == 0 { 0 } else { percent.max(33) }),
            Self::Unknown => None,
        }
    }
}
