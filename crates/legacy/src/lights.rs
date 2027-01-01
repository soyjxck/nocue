// SPDX-License-Identifier: GPL-3.0-or-later
// Passing lighting commands. OpenRGB, Controllers/CorsairPeripheralController/CorsairPeripheralController.cpp
// (Adam Honse, GPL-2.0-or-later), SetLEDsKeyboardFull/Limited, StreamPacket, Submit*Colors.
// OpenLinkHub src/devices/<model>/<model>.go writeColor, setDeviceColor (GPL-3.0-or-later).
// K63 and 1B15 colour depths and packet lengths checked against ckb-next src/daemon/{usb.h,led_keyboard.c} (GPL-2.0, facts only).
use crate::model::{Format, Layout, Model, MouseKind};
use nocue_core::{color::Rgb, device::DeviceResult};

type SendPacket<'a> = &'a mut dyn FnMut(&[u8]) -> DeviceResult<()>;

pub(crate) fn start(model: Model, send: SendPacket<'_>) -> DeviceResult<()> {
    // OLH mm800.go setSoftwareMode, initLeds and st100.go setSoftwareMode.
    // Keyboards and mice that need special functions set them up with the input listener.
    match model.format {
        Format::Mat => {
            send(&[7, 4, 2])?;
            send(&[7, 5, 2, 0, 4])
        }
        Format::Stand => send(&[7, 4, 2]),
        // OpenRGB LightingControl.
        Format::Mouse(_) => send(&[7, 5, 2, 0, 1]),
        _ => send(&[7, 5, 2, 0, 3]),
    }
}

// OpenRGB SwitchMode(false). Also sent on failure part way through setup or a frame.
pub(crate) const HAND_BACK: &[u8] = &[7, 4, 1];

fn stream(data: &[u8], send: SendPacket<'_>) -> DeviceResult<()> {
    for (i, chunk) in data.chunks(60).enumerate() {
        let mut report = [0; 64];
        report[..3].copy_from_slice(&[0x7f, i as u8 + 1, chunk.len() as u8]);
        report[4..4 + chunk.len()].copy_from_slice(chunk);
        send(&report)?;
    }
    Ok(())
}

fn components(rgb: Rgb) -> [u8; 3] {
    [rgb.r, rgb.g, rgb.b]
}

pub(crate) fn show(model: Model, slots: &[u8], frame: &[Rgb], send: SendPacket<'_>) -> DeviceResult<()> {
    use Format::*;
    let mut report = [0; 64];
    let pixels = slots.iter().copied().zip(frame.iter().copied());
    match model.format {
        Mat | Stand | ThreeZones => {
            // OLH uses the fixed 14 hex on both accessories, including the nine-light stand.
            let header = if model.format == ThreeZones { [7, 0x25, 0, 0] } else { [7, 0x22, 0x14, 0] };
            report[..4].copy_from_slice(&header);
            for (slot, rgb) in pixels {
                let at = 4 + 3 * usize::from(slot);
                report[at..at + 3].copy_from_slice(&components(rgb));
            }
            send(&report)
        }
        Limited(_) => {
            // The oldest RGB boards have three bits per channel. OLH instead attempts full RGB.
            let mut data = [0; 216];
            // The first red STRAFE uses the packed format with its unused channels dark.
            let red = model.format == Limited(Layout::Strafe);
            if red {
                data[72..].fill(0x77);
            }
            for (slot, rgb) in pixels {
                for (plane, level) in components(rgb).into_iter().take(if red { 1 } else { 3 }).enumerate() {
                    let at = plane * 72 + usize::from(slot / 2);
                    data[at] |= (7 - (level >> 5)) << (4 * (slot % 2));
                }
            }
            stream(&data, send)?;
            send(&[7, 0x27, 0, 0, 216])
        }
        Full(_) | Red(_) => {
            // OLH k70lux/k70lux.go writeColor sends only the red plane, padded to 168 slots.
            let mono = matches!(model.format, Red(Layout::Lux | Layout::K63));
            let length = if mono || model.format == Full(Layout::Platinum) { 168 } else { 144 };
            let planes = if mono { 1 } else { 3 };
            for plane in 0..planes {
                let mut data = [0; 168];
                for (slot, rgb) in pixels.clone() {
                    if !matches!(model.format, Red(_)) || plane == 0 {
                        data[usize::from(slot)] = components(rgb)[plane];
                    }
                }
                stream(&data[..length], send)?;
                // K63 takes only the first four packets of the ordinary full-range sequence.
                let last = plane + 1 == planes && model.format != Red(Layout::K63);
                send(&[7, 0x28, plane as u8 + 1, 3, if last { 2 } else { 1 }])?;
            }
            Ok(())
        }
        // OLH darkcorergbseWU and darkcorergbseW use a separate constant colour per zone.
        // Never offered until its persistence and key handling have been verified.
        Mouse(MouseKind::DarkCore { .. }) => {
            for ((slot, Rgb { r, g, b }), kind) in pixels.zip([3, 5, 4]) {
                send(&[7, 0xaa, 0, 0, slot, 7, 0, 0, 100, r, g, b, r, g, b, kind])?;
            }
            Ok(())
        }
        Mouse(kind) => {
            if matches!(kind, MouseKind::Generic | MouseKind::Sabre) {
                report[..4].copy_from_slice(&[7, 0x22, 15, 0]);
                for (id, bytes) in report[4..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    bytes[0] = id as u8;
                }
                for (slot, rgb) in pixels {
                    let at = 5 + 4 * usize::from(slot);
                    report[at..at + 3].copy_from_slice(&components(rgb));
                }
            } else {
                report[..4].copy_from_slice(&[7, 0x22, frame.len() as u8, 1]);
                for (out, (slot, Rgb { r, g, b })) in report[4..].as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
                    out.copy_from_slice(&[slot, r, g, b]);
                }
            }
            send(&report)
        }
    }
}
