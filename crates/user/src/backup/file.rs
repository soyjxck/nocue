// SPDX-License-Identifier: GPL-3.0-or-later
//! How a backup looks from the outside: a line that says what it is, and then one section after the other.
//!
//! A section is four letters, the length of its content (u64, little-endian), the content, and the CRC-32 of all of that (u32, little-endian).
//! The last one is empty, and without it the file is incomplete. Whoever reads one believes no length: nothing is set aside before it has come.
use std::io::{self, Read, Write};

use nocue_core::ipc::{MAX_MEDIA_BYTES, MAX_MESSAGE_BYTES};

pub const MAGIC: &[u8] = b"noCUE backup\n";
/// What a section has besides its content.
pub const AROUND: u64 = 4 + 8 + 4;
/// For the JSON that says what a picture is, and the one at the beginning.
pub const MAX_ABOUT: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Version, date and program, as JSON.
    Head,
    /// The settings, as the service keeps them.
    Settings,
    /// What the keys of this user do, as the app keeps it.
    Keys,
    /// The length of a piece of JSON (u32, little-endian), the JSON with id and name, and the picture as it is in the library.
    Picture,
    End,
}

#[derive(Debug)]
pub enum Fault {
    Damaged,
    /// Whoever asked for it doesn't want it any more.
    Stopped,
    Disk,
}

impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Self {
        // It ends too early.
        if error.kind() == io::ErrorKind::UnexpectedEof { Self::Damaged } else { Self::Disk }
    }
}

impl Kind {
    const ALL: [Self; 5] = [Self::Head, Self::Settings, Self::Keys, Self::Picture, Self::End];

    const fn letters(self) -> [u8; 4] {
        *match self {
            Self::Head => b"HEAD",
            Self::Settings => b"SETT",
            Self::Keys => b"KEYS",
            Self::Picture => b"PICT",
            Self::End => b"DONE",
        }
    }

    const fn longest(self) -> u64 {
        match self {
            Self::Head => MAX_ABOUT as u64,
            Self::Settings | Self::Keys => MAX_MESSAGE_BYTES as u64,
            Self::Picture => (4 + MAX_ABOUT + MAX_MEDIA_BYTES) as u64,
            Self::End => 0,
        }
    }
}

const fn table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut sum = byte as u32;
        let mut bit = 0;
        while bit < 8 {
            sum = if sum & 1 == 1 { 0xEDB8_8320 ^ (sum >> 1) } else { sum >> 1 };
            bit += 1;
        }
        table[byte] = sum;
        byte += 1;
    }
    table
}

/// The CRC-32 that everybody uses, begun with `!0` and turned around at the end.
fn add(sum: u32, bytes: &[u8]) -> u32 {
    static TABLE: [u32; 256] = table();
    // One entry for each value of a byte.
    bytes.iter().fold(sum, |sum, byte| TABLE[usize::from(sum.to_le_bytes()[0] ^ byte)] ^ (sum >> 8))
}

pub fn write(to: &mut impl Write, kind: Kind, parts: &[&[u8]]) -> io::Result<()> {
    let length: u64 = parts.iter().map(|part| part.len() as u64).sum();
    if length > kind.longest() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut start = kind.letters().to_vec();
    start.extend(length.to_le_bytes());
    let sum = parts.iter().fold(add(!0, &start), |sum, part| add(sum, part));
    to.write_all(&start)?;
    parts.iter().try_for_each(|part| to.write_all(part))?;
    to.write_all(&(!sum).to_le_bytes())
}

/// The beginning of a section. Its content is still to be read.
pub struct Section {
    pub kind: Kind,
    pub length: u64,
    sum: u32,
}

impl Section {
    pub fn next(from: &mut impl Read) -> Result<Self, Fault> {
        let (mut letters, mut length) = ([0; 4], [0; 8]);
        from.read_exact(&mut letters)?;
        from.read_exact(&mut length)?;
        let sum = add(add(!0, &letters), &length);
        let kind = Kind::ALL.into_iter().find(|kind| kind.letters() == letters).ok_or(Fault::Damaged)?;
        let length = u64::from_le_bytes(length);
        if length > kind.longest() { Err(Fault::Damaged) } else { Ok(Self { kind, length, sum }) }
    }

    /// Goes through the content and keeps the first `keep` bytes of it. Nothing counts unless all of it is as it was written.
    pub fn read(self, from: &mut impl Read, keep: usize, is_stopped: &dyn Fn() -> bool) -> Result<Vec<u8>, Fault> {
        let mut kept = Vec::new();
        let (mut left, mut sum) = (self.length, self.sum);
        let mut piece = vec![0; 64 << 10];
        while left > 0 {
            if is_stopped() {
                return Err(Fault::Stopped);
            }
            let most = piece.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let read = match from.read(piece.get_mut(..most).unwrap_or_default()) {
                Ok(0) => return Err(Fault::Damaged),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            };
            let new = piece.get(..read).unwrap_or_default();
            sum = add(sum, new);
            kept.extend(new.iter().take(keep.saturating_sub(kept.len())));
            left = left.saturating_sub(read as u64);
        }
        let mut written = [0; 4];
        from.read_exact(&mut written)?;
        if u32::from_le_bytes(written) == !sum { Ok(kept) } else { Err(Fault::Damaged) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never() -> bool {
        false
    }

    #[test]
    fn the_checksum_is_the_usual_one() {
        assert_eq!(!add(!0, b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn a_section_comes_back_as_it_was_or_not_at_all() {
        let mut bytes = Vec::new();
        write(&mut bytes, Kind::Keys, &[b"one ", b"", b"two"]).unwrap();
        write(&mut bytes, Kind::End, &[]).unwrap();
        assert_eq!(bytes.len() as u64, 2 * AROUND + 7);
        let mut from = &bytes[..];
        let section = Section::next(&mut from).unwrap();
        assert_eq!((section.kind, section.length), (Kind::Keys, 7));
        assert_eq!(section.read(&mut from, usize::MAX, &never).unwrap(), b"one two");
        assert_eq!(Section::next(&mut from).unwrap().read(&mut from, 9, &never).unwrap(), b"");
        assert!(matches!(Section::next(&mut from), Err(Fault::Damaged)), "there is nothing more");

        let mut from = &bytes[..];
        assert_eq!(Section::next(&mut from).unwrap().read(&mut from, 3, &never).unwrap(), b"one");
        let mut from = &bytes[..];
        assert!(matches!(Section::next(&mut from).unwrap().read(&mut from, 3, &|| true), Err(Fault::Stopped)));

        // Any bit of it, and any end that comes too early.
        let read = |bytes: &[u8]| {
            let mut from = bytes;
            Section::next(&mut from)?.read(&mut from, usize::MAX, &never)
        };
        for at in 0..AROUND as usize + 7 {
            assert!(matches!(read(&bytes[..at]), Err(Fault::Damaged)), "{at}");
            for bit in 0..8 {
                let mut bytes = bytes.clone();
                bytes[at] ^= 1 << bit;
                assert!(matches!(read(&bytes), Err(Fault::Damaged)), "{at} {bit}");
            }
        }
    }

    #[test]
    fn nobody_sets_memory_aside_because_a_file_says_so() {
        let head = |kind: Kind, length: u64| [&kind.letters()[..], &length.to_le_bytes()].concat();
        for kind in Kind::ALL {
            assert!(matches!(Section::next(&mut &head(kind, kind.longest() + 1)[..]), Err(Fault::Damaged)));
            let whole = head(kind, kind.longest());
            let mut from = &whole[..];
            let section = Section::next(&mut from).unwrap();
            assert!(matches!(section.read(&mut from, usize::MAX, &never), Err(Fault::Damaged)));
        }
        assert!(matches!(Section::next(&mut &b"WHAT\0\0\0\0\0\0\0\0"[..]), Err(Fault::Damaged)));
        assert!(write(&mut Vec::new(), Kind::Head, &[&[0; MAX_ABOUT], b"1"]).is_err());
    }
}
