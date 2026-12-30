// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use nocue_core::{
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Fault, ScreenDevice},
    limit::Limit,
    screen::{MAX_SCREEN_JPEG, SCREEN_SIZE},
};

use crate::{model::Model, wire::Wire};

const HEADER: usize = 8;
const CHUNK: usize = crate::wire::PACKET - HEADER;

/// Both display types use this envelope. A picture always starts at zero, even after an interrupted frame.
/// As in iCUE, flag the last packet even when it is exactly full.
pub(crate) fn packets(data: &[u8], mark: u8) -> impl Iterator<Item = [u8; crate::wire::PACKET]> + '_ {
    let chunks = data.chunks(CHUNK);
    let count = chunks.len();
    chunks.enumerate().map(move |(index, chunk)| {
        let [low, high] = (chunk.len() as u16).to_le_bytes();
        let mut packet = [0; crate::wire::PACKET];
        packet[..HEADER].copy_from_slice(&[0x02, 0x05, mark, u8::from(index + 1 == count), index as u8, 0x00, low, high]);
        packet[HEADER..HEADER + chunk.len()].copy_from_slice(chunk);
        packet
    })
}

const PICTURE_TIME: Duration = Duration::from_secs(2);

// What it can be set to.
const BRIGHTNESS: u8 = 0x0B;
const ROTATION: u8 = 0x0C;
// What it can be asked for.
pub const FIRMWARE: u8 = 0x05;

pub struct Lcd {
    wire: Wire,
    model: &'static Model,
    identity: DeviceIdentity,
}

impl Lcd {
    pub fn new(wire: Wire, model: &'static Model, id: String, limit: &Limit) -> DeviceResult<Self> {
        let turn = wire.turn(limit)?;
        // A screen that refuses any of this still shows pictures, so only a lost connection or a stop counts. There is no goodbye to say
        // yet: until the first picture arrives it goes on with what it showed before.
        let firmware = if model.tells_firmware { unless_over(wire.ask(&turn, FIRMWARE, limit))? } else { None };
        // The renderer turns the picture. iCUE lets the screen do it and may have left it turned.
        unless_over(wire.set(&turn, ROTATION, 0, limit))?;
        drop(turn);
        let firmware = firmware.and_then(|answer| version(&answer));
        let identity = DeviceIdentity { id, name: model.name.into(), firmware, is_tested: model.is_tested };
        Ok(Self { wire, model, identity })
    }

    fn send(&self, command: u8, value: u8, limit: &Limit) -> DeviceResult<()> {
        let turn = self.wire.turn(limit)?;
        self.wire.set(&turn, command, value, limit)
    }
}

/// An error only when it makes no sense to go on.
pub fn unless_over<T>(result: DeviceResult<T>) -> DeviceResult<Option<T>> {
    match result {
        Err(e) if matches!(e.fault, Fault::ConnectionLost | Fault::Stopped) => Err(e),
        result => Ok(result.ok()),
    }
}

/// Text such as "0.1.0.21", from the seventh byte on.
pub fn version(answer: &[u8]) -> Option<String> {
    let text: String = answer.get(6..)?.iter().take_while(|byte| **byte != 0).take(16).map(|byte| char::from(*byte)).collect();
    let is_version = text.starts_with(|c: char| c.is_ascii_digit()) && text.chars().all(|c| c.is_ascii_digit() || c == '.');
    is_version.then_some(text)
}

impl Device for Lcd {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    fn close(&self) {
        self.wire.close();
    }
}

impl ScreenDevice for Lcd {
    fn size(&self) -> (u32, u32) {
        (SCREEN_SIZE as u32, SCREEN_SIZE as u32)
    }

    fn max_fps(&self) -> u32 {
        30
    }

    fn show_jpeg(&self, jpeg: &[u8], limit: &Limit) -> DeviceResult<()> {
        if jpeg.len() < 4 || !jpeg.starts_with(&[0xFF, 0xD8]) || !jpeg.ends_with(&[0xFF, 0xD9]) {
            return Err(DeviceError::not_allowed("This is not a complete JPEG."));
        }
        if jpeg.len() > MAX_SCREEN_JPEG {
            return Err(DeviceError::not_allowed(format!("The screen takes at most {MAX_SCREEN_JPEG} bytes per picture.")));
        }
        let limit = limit.at_most(PICTURE_TIME);
        let turn = self.wire.turn(&limit)?;
        for packet in packets(jpeg, self.model.mark) {
            self.wire.write(&turn, &packet, &limit)?;
        }
        Ok(())
    }

    /// Does nothing on a screen for which nobody knows how.
    fn set_brightness(&self, percent: u8, limit: &Limit) -> DeviceResult<()> {
        if percent > 100 {
            return Err(DeviceError::not_allowed("The brightness goes from 0 to 100."));
        }
        match self.model.brightness.value(percent) {
            Some(value) => self.send(BRIGHTNESS, value, limit),
            None => Ok(()),
        }
    }

    /// In the end it is as bright as it can be, because whatever it shows without a program would stay dark otherwise. The reference
    /// forgets that for the NAUTILUS.
    fn release(&self, limit: &Limit) -> DeviceResult<()> {
        let bright = self.model.brightness.value(100).map(|value| (BRIGHTNESS, value));
        let mut result = Ok(());
        for (command, value) in [(0x1E, 0x01), (0x1D, 0x00)].into_iter().chain(bright) {
            // One refused command must not keep the others from being sent.
            match self.send(command, value, limit) {
                Err(e) if matches!(e.fault, Fault::ConnectionLost | Fault::Stopped) => return Err(e),
                sent => result = result.and(sent),
            }
        }
        result
    }
}
