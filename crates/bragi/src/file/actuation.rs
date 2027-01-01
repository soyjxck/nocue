// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{k70max,k70protkl,clipperpromini60,vanguard96pro}/*.go: keyActuations, setupKeyActuation,
// UpdateDeviceKeyActuation and writeKeyActuation, Nikola Jurkovic, GPL-3.0-or-later.
// Size then read uses the Bragi sequence from slipstream.go getDevices. OpenLinkHub does not verify actuation table reads.
//! Only change actuation if the keyboard returns all four complete tables in the exact format that it accepts.
use super::*;

/// All distances are tenths of a millimetre. The bounds keep existing reset and secondary actions valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actuation {
    pub key: u8,
    pub point: u8,
    pub min: u8,
    pub max: u8,
    pub reset: Option<u8>,
    pub secondary: u8,
    pub secondary_enabled: bool,
    pub secondary_reset: Option<u8>,
}

impl Actuation {
    pub fn secondary_min(self) -> u8 {
        self.point.saturating_add(4).max(self.secondary_reset.unwrap_or_default().saturating_add(1))
    }
}

/// Each operation affects a single byte in a single table. The reset enable flags are paired across two files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActuationEdit {
    Primary(u8),
    Reset(u8),
    EnableSecondary(bool),
    Secondary(u8),
    SecondaryReset(u8),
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
        let rows = self.exact_record(File::actuation(id), 3 + keys.len() * 3)?;
        if rows.first().copied().map(usize::from) != Some(keys.len()) {
            return Err(invalid());
        }
        for (row, &expected) in rows[1..].as_chunks::<3>().0.iter().zip(keys) {
            if row[0] != expected || row[1] > 1 || !(1..=40).contains(&row[2]) {
                return Err(invalid());
            }
        }
        Ok(rows)
    }

    fn thresholds(&self, keys: &[u8]) -> DeviceResult<[Vec<u8>; 4]> {
        Ok([
            self.actuation_rows(0x32, keys)?,
            self.actuation_rows(0x38, keys)?,
            self.actuation_rows(0x33, keys)?,
            self.actuation_rows(0x39, keys)?,
        ])
    }

    fn points(keys: &[u8], [first, reset, second, second_reset]: &[Vec<u8>; 4]) -> DeviceResult<Vec<Actuation>> {
        let mut points = Vec::new();
        // The four tables have the same checked length and key order.
        for (n, &key) in keys.iter().enumerate() {
            let flag = n * 3 + 2;
            let at = flag + 1;
            let min = if reset[flag] == 1 { reset[at] + 1 } else { 2 };
            let max = if second[flag] == 1 { second[at].saturating_sub(4) } else { 40 };
            if first[flag] != 1
                || reset[flag] != second_reset[flag]
                || !(min..=max).contains(&first[at])
                || (second[flag] == 1 && second_reset[flag] == 1 && second_reset[at] >= second[at])
            {
                return Err(invalid());
            }
            points.push(Actuation {
                key,
                point: first[at],
                min,
                max,
                reset: (reset[flag] == 1).then_some(reset[at]),
                secondary: second[at],
                secondary_enabled: second[flag] == 1,
                secondary_reset: (second_reset[flag] == 1).then_some(second_reset[at]),
            });
        }
        Ok(points)
    }

    pub fn actuation(&mut self) -> DeviceResult<Vec<Actuation>> {
        let _turn = self.acquire()?;
        let Some(keys) = self.actuation_keys() else { return Ok(Vec::new()) };
        Self::points(&keys, &self.thresholds(&keys)?)
    }

    /// Kept. A single changed key, all other bytes preserved. Never automatically retry a failed transfer.
    pub fn set_actuation(&mut self, key: u8, point: u8) -> DeviceResult<()> {
        self.edit_actuation(key, ActuationEdit::Primary(point)).map(|_| ())
    }

    /// Return the confirmed settings so dependent ranges and visibility can change immediately.
    pub fn edit_actuation(&mut self, key: u8, change: ActuationEdit) -> DeviceResult<Vec<Actuation>> {
        let _turn = self.acquire()?;
        let not_allowed = || DeviceError::not_allowed("That actuation point is unavailable on this keyboard.");
        let keys = self.actuation_keys().ok_or_else(not_allowed)?;
        let index = keys.iter().position(|&k| k == key).ok_or_else(not_allowed)?;
        let mut tables = self.thresholds(&keys)?;
        let points = Self::points(&keys, &tables)?;
        let old = points.get(index).ok_or_else(invalid)?;
        let at = 3 + index * 3;
        let (table, id, offset, value) = match change {
            ActuationEdit::Primary(v) if (old.min..=old.max).contains(&v) => (0, 0x32, at, v),
            ActuationEdit::Reset(v) if old.reset.is_some() && (1..old.point).contains(&v) => (1, 0x38, at, v),
            ActuationEdit::EnableSecondary(on) if !on || old.secondary >= old.secondary_min() => (2, 0x33, at - 1, u8::from(on)),
            ActuationEdit::Secondary(v) if old.secondary_enabled && (old.secondary_min()..=40).contains(&v) => (2, 0x33, at, v),
            ActuationEdit::SecondaryReset(v)
                if old.secondary_enabled && old.secondary_reset.is_some() && (1..old.secondary).contains(&v) =>
            {
                (3, 0x39, at, v)
            }
            _ => return Err(not_allowed()),
        };
        let byte = tables[table].get_mut(offset).ok_or_else(invalid)?;
        if *byte == value {
            return Ok(points);
        }
        *byte = value;
        let updated = Self::points(&keys, &tables)?;
        self.write(File::actuation(id), &tables[table])?;
        if self.actuation_rows(id, &keys)? != tables[table] {
            return Err(invalid());
        }
        Ok(updated)
    }
}
