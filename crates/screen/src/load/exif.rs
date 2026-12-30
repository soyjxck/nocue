// SPDX-License-Identifier: GPL-3.0-or-later
/// Phones store photos as the sensor saw them, with a note about which way is up: 1 is upright, up to 8. `None` when it says nothing.
pub fn orientation(exif: &[u8]) -> Option<u8> {
    let exif = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
    let big_endian = exif.starts_with(b"MM");
    let number = |at: usize, count: usize| {
        let bytes = exif.get(at..at.checked_add(count)?)?.iter();
        let add = |sum: usize, byte: &u8| sum << 8 | usize::from(*byte);
        Some(if big_endian { bytes.fold(0, add) } else { bytes.rev().fold(0, add) })
    };
    if number(2, 2)? != 42 {
        return None;
    }
    let list = number(4, 4)?;
    let entry = (0..number(list, 2)?).map(|i| list + 2 + i * 12).find(|entry| number(*entry, 2) == Some(0x0112))?;
    u8::try_from(number(entry + 8, 2)?).ok().filter(|value| (1..=8).contains(value))
}
