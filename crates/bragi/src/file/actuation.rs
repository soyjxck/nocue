// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{k70max,k70protkl,clipperpromini60,vanguard96pro}/*.go: keyActuations, setupKeyActuation,
// UpdateDeviceKeyActuation and writeKeyActuation, Nikola Jurkovic, GPL-3.0-or-later.
// Size then read uses the Bragi sequence from slipstream.go getDevices. OpenLinkHub does not verify actuation table reads.
//! Only expose primary actuation if the keyboard returns all four complete tables in the exact format that it accepts.
use super::*;

/// All distances are tenths of a millimetre. The bounds keep existing reset and secondary actions valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actuation {
    pub key: u8,
    pub point: u8,
    pub min: u8,
    pub max: u8,
}

impl File {
    fn actuation(id: u16) -> Self {
        Self { id, handle: Handle::Two, kind: Some(0x30), class: Some(WriteClass::Kept), data_length_only: false }
    }

    pub(super) fn is_actuation(self) -> bool {
        matches!(self.id, 0x32 | 0x38 | 0x33 | 0x39) && self == Self::actuation(self.id)
    }
}

fn invalid() -> DeviceError {
    DeviceError::bad_reply("The keyboard did not confirm its actuation settings.")
}

impl Call<'_> {
    /// Returns no rows outside a supported wired keyboard's existing software session.
    fn actuation_keys(&self) -> Option<Vec<u8>> {
        let info = self.wire.info();
        if !self.wire.route.software.load(Ordering::Acquire) || info.vendor_id != 0x1B1C || info.input_len != info.output_len {
            return None;
        }
        let tail = [100, 101, 105, 106, 107, 108, 109, 110, 111, 115, 116, 117, 118, 119, 122];
        let keys = match (info.product_id, info.output_len, self.wire.address) {
            (0x1BC0, 129, Wrapping::V1(0)) => (4..=99).chain(tail).collect(),
            (0x2B14, 257, Wrapping::V1(0)) => (4..=40).chain(42..=57).chain(tail).collect(),
            (0x2B31, 65, Wrapping::Session { target: 0, .. }) | (0x2B0E, 1025, Wrapping::Session { target: 0, .. }) => {
                (4..=49).chain(51..=70).chain([76]).chain(79..=99).chain([105, 106, 107, 108, 110, 111, 122, 136]).collect()
            }
            _ => return None,
        };
        Some(keys)
    }

    fn actuation_rows(&self, id: u16, keys: &[u8]) -> DeviceResult<Vec<u8>> {
        let file = File::actuation(id);
        self.access(file, false, || {
            let size = self.command(&[9, 2])?;
            let n = u32::from_le_bytes(*size.first_chunk().ok_or_else(invalid)?) as usize;
            if n != 3 + keys.len() * 3 {
                return Err(invalid());
            }
            let mut bytes = Vec::with_capacity(n);
            while bytes.len() < n {
                let part = self.wire.exchange(&[8, 2], false, false, Check::One, self.limit)?;
                if part.is_empty() {
                    return Err(invalid());
                }
                bytes.extend(part.into_iter().take(n - bytes.len()));
            }
            let rows = file.decode(bytes)?;
            if rows.first().copied().map(usize::from) != Some(keys.len()) {
                return Err(invalid());
            }
            for (row, &expected) in rows[1..].as_chunks::<3>().0.iter().zip(keys) {
                if row[0] != expected || row[1] > 1 || !(1..=40).contains(&row[2]) {
                    return Err(invalid());
                }
            }
            Ok(rows)
        })
    }

    fn thresholds(&self, keys: &[u8]) -> DeviceResult<(Vec<u8>, Vec<Actuation>)> {
        let first = self.actuation_rows(0x32, keys)?;
        let reset = self.actuation_rows(0x38, keys)?;
        let second = self.actuation_rows(0x33, keys)?;
        let second_reset = self.actuation_rows(0x39, keys)?;
        let mut points = Vec::new();
        // The four tables have the same checked length and key order.
        for (n, &key) in keys.iter().enumerate() {
            let flag = n * 3 + 2;
            let at = flag + 1;
            let min = if reset[flag] == 1 { reset[at] + 1 } else { 2 };
            let max = if second[flag] == 1 { second[at].saturating_sub(4) } else { 40 };
            if first[flag] != 1
                || !(min..=max).contains(&first[at])
                || (second[flag] == 1 && second_reset[flag] == 1 && second_reset[at] >= second[at])
            {
                return Err(invalid());
            }
            points.push(Actuation { key, point: first[at], min, max });
        }
        Ok((first, points))
    }

    pub fn actuation(&mut self) -> DeviceResult<Vec<Actuation>> {
        let _turn = self.acquire()?;
        let Some(keys) = self.actuation_keys() else { return Ok(Vec::new()) };
        self.thresholds(&keys).map(|(_, points)| points)
    }

    /// Kept. A single changed key, all other bytes preserved. Never automatically retry a failed transfer.
    pub fn set_actuation(&mut self, key: u8, point: u8) -> DeviceResult<()> {
        let _turn = self.acquire()?;
        let not_allowed = || DeviceError::not_allowed("That actuation point is unavailable on this keyboard.");
        let keys = self.actuation_keys().ok_or_else(not_allowed)?;
        let index = keys.iter().position(|&k| k == key).ok_or_else(not_allowed)?;
        let (mut first, points) = self.thresholds(&keys)?;
        let old = points.get(index).ok_or_else(invalid)?;
        if !(old.min..=old.max).contains(&point) {
            return Err(not_allowed());
        }
        if old.point != point {
            *first.get_mut(3 + index * 3).ok_or_else(invalid)? = point;
            self.write(File::actuation(0x32), &first)?;
            if self.actuation_rows(0x32, &keys)? != first {
                return Err(invalid());
            }
        }
        Ok(())
    }
}
