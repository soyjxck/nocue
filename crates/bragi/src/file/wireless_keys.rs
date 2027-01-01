// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{k57rgbW,k100airW,vanguard96W,vanguard99airW,k70coretklW,makr75W}/*.go setupKeyAssignment,
// writeKeyAssignment, TriggerKeyAssignment and database/keyboard/{k57rgb,k100air,vanguard96W,vanguard99air,k70coretklW,makr75}.json
// (Nikola Jurkovic, GPL-3.0-or-later). MAKR 75 status LED from makr75W.go controlLockLedColor, initLeds and writeColorExtra.
// K100 AIR top bar from the same project's k100airW.go controlTopBar, initLeds and writeColorTopBar.
// K65 PLUS receiver and dial from k65plusWdongle.go addDevices and k65plusW.go setSoftwareMode, setupKeyAssignment and TriggerKeyAssignment.
//! Transient controls only, after a verified pairing, live listener and mode switch. Leave typing keys and profiles untouched.
use super::*;
use crate::SoftwareMode;

#[derive(Clone, Copy)]
pub struct WirelessKeys {
    size: usize,
    keys: &'static [u8],
    normal: u8,
    pub mode: SoftwareMode,
}

impl WirelessKeys {
    pub fn contains(self, key: u8) -> bool {
        self.keys.contains(&key)
    }
}

impl Wire {
    /// The caller gets the child product from the receiver roster. Only allow the corresponding receiver generation.
    pub fn wireless_keys(&self, product: u16) -> Option<WirelessKeys> {
        let info = self.info();
        if (info.vendor_id, info.usage_page, info.usage, info.input_len, info.output_len) != (0x1b1c, 0xff42, 1, 65, 65)
            || info.interface != Some(1)
        {
            return None;
        }
        let (size, keys, normal): (_, &'static [u8], _) = match (info.product_id, self.address, product) {
            (0x1bdc | 0x2b00, Wrapping::V1(1..=7), 0x1b6e) => (137, &[102, 103, 104, 123, 124, 125, 126, 131, 132, 133, 134, 135, 136], 1),
            (0x1bdc | 0x2b00, Wrapping::V1(1..=7), 0x1bab) => (135, &[102, 103, 104, 124, 125, 126, 131, 132, 133, 134], 0x39),
            // K70 CORE TKL and MAKR 75 report dial turns separately. No key should change hands.
            (0x1bdc | 0x2b00, Wrapping::V1(1..=7), 0x2b02 | 0x2b04) => (123, &[], 0x39),
            (0x2b07, Wrapping::V1(1), 0x2b10 | 0x2b11 | 0x2b23) => (123, &[], 0x39),
            (0x2b1b, Wrapping::Session { target: 1..=7, session: 1 }, 0x2b0f) => (139, &[131, 132, 133, 134, 135], 0x39),
            (0x2b1b, Wrapping::Session { target: 1..=7, session: 1 }, 0x2b21) => (141, &[131, 132, 133, 134, 135, 136, 137], 0x39),
            _ => return None,
        };
        let mode = if info.product_id == 0x2b07 { SoftwareMode::Normal } else { SoftwareMode::Wireless };
        Some(WirelessKeys { size, keys, normal, mode })
    }
}

impl Call<'_> {
    fn in_wireless_mode(&self, mode: SoftwareMode) -> DeviceResult<bool> {
        Ok(self.wire.route.software.load(Ordering::Acquire)
            && self.wire.exchange(&[2, 3, 0], false, true, Check::Mode, self.limit)?.first() == Some(&(mode as u8)))
    }

    /// Only change ownership of known extra keys. Read both before and after under the same turn.
    pub fn wireless_map(&mut self, product: u16, previous: &[u8], wanted: &[u8]) -> DeviceResult<()> {
        let denied = || DeviceError::not_allowed("These wireless keys cannot be reassigned.");
        let keys = self.wire.wireless_keys(product).ok_or_else(denied)?;
        if !previous.iter().chain(wanted).all(|&key| keys.contains(key)) {
            return Err(denied());
        }
        let _turn = self.acquire()?;
        if !self.in_wireless_mode(keys.mode)? {
            return Err(denied());
        }
        let invalid = || DeviceError::bad_reply("The wireless keyboard did not confirm its key map.");
        let mut map = self.exact_record(File::BUTTONS, keys.size)?;
        // Plain K57 entries are boolean. Layered boards use bits 0..5, with bit zero for the key alone.
        // Do not perpetuate a map in which a letter, digit or modifier has already been taken.
        let mask = if keys.normal == 1 { 1 } else { 0x3f };
        if map.iter().any(|&byte| byte > mask) || (4..=39).chain(105..=111).any(|n| map[n] & 1 == 0) {
            return Err(invalid());
        }
        let mut changed = false;
        for &key in keys.keys {
            // An unrequested media button may have its own behaviour. Leave it exactly as found.
            if key < 131 && !previous.contains(&key) && !wanted.contains(&key) {
                continue;
            }
            let byte = map.get_mut(usize::from(key)).ok_or_else(invalid)?;
            if *byte != keys.normal - u8::from(previous.contains(&key)) {
                return Err(invalid());
            }
            let new = keys.normal - u8::from(wanted.contains(&key));
            changed |= *byte != new;
            *byte = new;
        }
        if changed {
            self.write(File::BUTTONS, &map)?;
            if self.exact_record(File::BUTTONS, keys.size)? != map {
                return Err(invalid());
            }
        }
        Ok(())
    }

    /// Only the separate, passing status file. Never send a frame to a wireless keyboard's stored effect file.
    pub fn wireless_lock_color(&mut self, product: u16, change: Option<([u8; 3], [u8; 3])>) -> DeviceResult<[u8; 3]> {
        let _turn = self.acquire()?;
        let (ids, led): (&[u8], usize) = match product {
            0x1bab => (&[0, 2, 1, 3, 0x72, 0x71, 0x80, 0x6c], 4),
            0x2b04 => (&[0], 0),
            _ => return Err(DeviceError::not_allowed("Wireless lock lighting is unavailable.")),
        };
        if self.wire.wireless_keys(product).is_none() || !self.in_wireless_mode(SoftwareMode::Wireless)? {
            return Err(DeviceError::not_allowed("Wireless lock button lighting is unavailable."));
        }
        let invalid = || DeviceError::bad_reply("The keyboard did not confirm its lock light colour.");
        let size = 2 + 5 * ids.len();
        let read = || {
            self.with_handle(File::STATUS, true, false, || {
                if !self.command(&[9, 0])?.starts_with(&(size as u32).to_le_bytes()) {
                    return Err(invalid());
                }
                let reply = self.wire.exchange(&[8, 0], false, false, Check::One, self.limit)?;
                let record = File::STATUS.decode(reply.get(..size).ok_or_else(invalid)?.to_vec())?;
                // Five bytes per entry. Keep every other indicator and all opacity bytes intact.
                if !record.iter().step_by(5).eq(ids) || record.get(led * 5 + 4) != Some(&0xff) {
                    return Err(invalid());
                }
                Ok(record)
            })
        };
        let mut record = read()?;
        let color = record.get_mut(led * 5 + 1..).and_then(<[_]>::first_chunk_mut::<3>).ok_or_else(invalid)?;
        let current = *color;
        let Some((expected, wanted)) = change else { return Ok(current) };
        if current == wanted {
            return Ok(current);
        }
        if current != expected {
            return Err(invalid());
        }
        *color = wanted;
        self.with_handle(File::STATUS, true, false, || {
            let mut packet = vec![6, 0];
            packet.extend(File::STATUS.encode(&record)?);
            self.write_once(&packet)
        })?;
        if read()? != record {
            return Err(invalid());
        }
        Ok(wanted)
    }
}
