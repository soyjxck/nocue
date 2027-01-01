// SPDX-License-Identifier: GPL-3.0-or-later
// Linux drivers/hid/hid-corsair-void.c, corsair_void_request_status and corsair_void_raw_event (GPL-2.0-or-later).
// OpenLinkHub src/devices/voideliteW/voideliteW.go and hs80rgb/hs80rgb.go, writeColor (GPL-3.0-or-later).
// HeadsetControl lib/devices/corsair_void_rich.hpp, getBattery and earcup control (GPL-3.0).
// OpenLinkHub src/devices/hs80rgb/hs80rgb.go getDeviceFirmware and src/common/common.go GetBcdDeviceHex (GPL-3.0-or-later).
use crate::{Model, Series, battery, flag};
use nocue_core::{
    device::{DeviceError, DeviceResult, Measured},
    hid::HidConnection,
    limit::Limit,
};

pub(crate) fn usb_version(value: u16) -> Option<String> {
    let [major, minor] = value.to_be_bytes();
    (value != 0 && major != 255 && minor != 255).then(|| format!("{major}.{minor:02}"))
}

fn send(hid: &dyn HidConnection, bytes: &[u8], limit: &Limit) -> DeviceResult<()> {
    limit.check()?;
    let size = hid.info().output_len;
    if !(bytes.len()..=64).contains(&size) {
        return Err(DeviceError::bad_reply("The headset expects a different report size."));
    }
    let mut out = bytes.to_vec();
    out.resize(size, 0);
    hid.write(&out, limit)
}

fn query(hid: &dyn HidConnection, report: u8, limit: &Limit) -> DeviceResult<Vec<u8>> {
    limit.check()?;
    hid.discard_input()?;
    send(hid, &[0xc9, report], limit)?;
    let mut reply = vec![0; hid.info().input_len];
    for _ in 0..8 {
        limit.check()?;
        let n = hid.read(&mut reply, limit)?;
        if n != reply.len() {
            return Err(DeviceError::bad_reply("The headset returned an incomplete report."));
        }
        if reply.first() == Some(&report) {
            return Ok(reply);
        }
    }
    Err(DeviceError::bad_reply("The headset did not answer the request."))
}

pub(crate) fn status(hid: &dyn HidConnection, model: Model, limit: &Limit) -> DeviceResult<Option<Vec<Measured>>> {
    let reply = query(hid, 0x64, limit)?;
    let &[0x64, _, capacity, link, charge, ..] = reply.as_slice() else {
        return Err(DeviceError::bad_reply("The headset did not return its status."));
    };
    let mut values = vec![];
    if model.wireless() {
        if matches!(link, 38 | 49 | 51 | 52) || charge == 0 {
            return Ok(None);
        }
        if link != 177 || !(1..=5).contains(&charge) {
            return Err(DeviceError::bad_reply("Unknown headset connection or battery state."));
        }
        let level = capacity & 0x7f;
        if level <= 100 {
            values.push(battery(f64::from(level)));
        }
        // Linux distinguishes full (4) from charging (5).
        values.push(flag("charging", "Charging", charge == 5));
        // These states come from the headset. Capacity can be missing or offset while charging.
        // The shutdown warning (3) is documented only for VOID, not for HS70.
        if model.series == Series::Void || charge != 3 {
            values.push(flag("battery.low", "Battery low", matches!(charge, 2 | 3)));
        }
        if model.series == Series::Void {
            values.push(flag("battery.critical", "Battery critical", charge == 3));
            values.push(flag("battery.full", "Fully charged", charge == 4));
        }
    } else if link != 16 {
        return Err(DeviceError::bad_reply("The headset did not report a wired connection."));
    }
    // Keep the original sensor ID for saved conditions, but distinguish the physical
    // position from the actual audio mute state, which the button can also change.
    values.push(flag("muted", "Microphone boom raised", capacity & 0x80 != 0));
    Ok(Some(values))
}

// Linux hid-corsair-void.c, corsair_void_firmware_work_handler and corsair_void_raw_event.
// Report 66 has two versions. An offline headset can still have a receiver version.
pub(crate) fn firmware(hid: &dyn HidConnection, receiver: bool, limit: &Limit) -> DeviceResult<Option<String>> {
    let reply = query(hid, 0x66, limit)?;
    let &[0x66, a, b, x, y, ..] = reply.as_slice() else {
        return Err(DeviceError::bad_reply("The headset did not return its firmware version."));
    };
    let (major, minor) = if receiver { (a, b) } else { (x, y) };
    Ok(((major, minor) != (0, 0) && major != 255 && minor != 255).then(|| format!("{major}.{minor:02}")))
}

// Passing. VOID LP55231 register 05. Hardware-mode masks and report 65 are protocol facts from
// HeadsetControl corsair_void_rich.hpp. Leave the microphone channels and the mute button with firmware.
pub(crate) fn earcups(hid: &dyn HidConnection, on: bool, limit: &Limit) -> DeviceResult<()> {
    if !query(hid, 0x65, limit)?.starts_with(&[0x65, 0]) {
        return Err(DeviceError::bad_reply("The headset is in software mode. Close other lighting programs and reconnect it."));
    }
    send(hid, &[0xcb, 1, 5, if on { 0xff } else { 0x30 }], limit)
}

// Full RGB would need software mode. Keep these packets out of the driver until mute works independently.
#[cfg(test)]
pub(crate) fn rgb(colors: &[nocue_core::color::Rgb]) -> Vec<u8> {
    match colors {
        [a] => vec![0xcb, 3, 0x1c, a.r, 0x16, a.g, 0x17, a.b],
        [a, b] => vec![0xcb, 6, 0x1c, a.r, 0x1d, b.r, 0x16, a.g, 0x18, b.g, 0x17, a.b, 0x19, b.b],
        _ => panic!("expected one or two headset zones"),
    }
}
