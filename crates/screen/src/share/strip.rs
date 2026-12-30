// SPDX-License-Identifier: GPL-3.0-or-later
//! Takes out of a picture what it says about its owner, such as the place where a photo was taken, or the film that a phone hides behind it.
//! The picture itself is not touched. Only what is known to be needed to show it right stays, and everything else goes, known or not.
use crate::load::exif;

/// `None` for a file that is not as expected, because then nobody knows what else is in it.
pub fn strip(file: &[u8]) -> Option<Vec<u8>> {
    match file {
        [0xFF, 0xD8, ..] => jpeg(file),
        [0x89, b'P', b'N', b'G', ..] => png(file),
        [b'G', b'I', b'F', ..] => gif(file),
        [b'R', b'I', b'F', b'F', ..] => webp(file),
        _ => None,
    }
}

/// Only which way is up. `None` if it is upright.
fn only_orientation(exif: Option<&[u8]>) -> Option<Vec<u8>> {
    let orientation = exif.and_then(exif::orientation).filter(|orientation| *orientation > 1)?;
    let mut only = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
    only.extend([orientation, 0, 0, 0, 0, 0, 0]);
    Some(only)
}

fn jpeg(file: &[u8]) -> Option<Vec<u8>> {
    let (mut kept, mut exif) = (Vec::<u8>::with_capacity(file.len()), None);
    let mut at = 2;
    loop {
        if *file.get(at)? != 0xFF {
            return None;
        }
        let mark = *file.get(at + 1)?;
        // Any number of FF may come before a mark.
        if mark == 0xFF {
            at += 1;
            continue;
        }
        // Whatever comes after the end belongs to nobody.
        if mark == 0xD9 {
            kept.extend([0xFF, 0xD9]);
            break;
        }
        let length = usize::from(u16::from_be_bytes(*file.get(at + 2..)?.first_chunk()?));
        let segment = file.get(at..at + 2 + length)?;
        let content = segment.get(4..)?;
        let is_needed = match mark {
            // Sizes, tables, and what comes before the pixels of a pass.
            0xC0..=0xCF | 0xDA..=0xDD => true,
            // Without the small picture that may be in there, which can show more than the large one does.
            0xE0 => content.starts_with(b"JFIF\0") && content.len() == 14,
            0xE1 if content.starts_with(b"Exif\0\0") => {
                exif = exif.or(Some(content));
                false
            }
            0xE2 => content.starts_with(b"ICC_PROFILE\0"),
            // How the colours are stored.
            0xEE => content.starts_with(b"Adobe"),
            _ => false,
        };
        if is_needed {
            kept.extend(segment);
        }
        at += 2 + length;
        if mark == 0xDA {
            // Pixels, up to a mark that is not one of those that are put between them.
            let pixels = file.get(at..)?.windows(2).position(|pair| pair[0] == 0xFF && !matches!(pair[1], 0 | 0xD0..=0xD7))?;
            kept.extend(&file[at..at + pixels]);
            at += pixels;
        }
    }
    let mut result = vec![0xFF, 0xD8];
    if let Some(only) = only_orientation(exif) {
        let content = [b"Exif\0\0", only.as_slice()].concat();
        result.extend([0xFF, 0xE1]);
        result.extend((content.len() as u16 + 2).to_be_bytes());
        result.extend(content);
    }
    result.extend(kept);
    Some(result)
}

fn png(file: &[u8]) -> Option<Vec<u8>> {
    // The see-through colour, how the colours are meant, and the frames of an animation.
    const ALSO: [&[u8]; 9] = [b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"cICP", b"acTL", b"fcTL", b"fdAT"];
    let (mut result, mut rest) = (file.get(..8)?.to_vec(), file.get(8..)?);
    let (mut exif, mut before_picture) = (None, 8);
    loop {
        let length = usize::try_from(u32::from_be_bytes(*rest.first_chunk()?)).ok()?;
        let (chunk, next) = rest.split_at_checked(length.checked_add(12)?)?;
        let name = &chunk[4..8];
        // A capital letter means that nobody can show the picture without it.
        if name[0].is_ascii_uppercase() || ALSO.contains(&name) {
            result.extend(chunk);
        }
        match name {
            b"IHDR" => before_picture = result.len(),
            b"eXIf" => exif = Some(&chunk[8..8 + length]),
            b"IEND" => break,
            _ => {}
        }
        rest = next;
    }
    if let Some(only) = only_orientation(exif) {
        let named = [b"eXIf", only.as_slice()].concat();
        let chunk = [&(only.len() as u32).to_be_bytes(), named.as_slice(), &crc(&named).to_be_bytes()].concat();
        result.splice(before_picture..before_picture, chunk);
    }
    Some(result)
}

/// As PNG wants it at the end of a chunk.
fn crc(data: &[u8]) -> u32 {
    let step =
        |crc: u32, byte: &u8| (0..8).fold(crc ^ u32::from(*byte), |crc, _| if crc & 1 == 1 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 });
    !data.iter().fold(!0, step)
}

fn gif(file: &[u8]) -> Option<Vec<u8>> {
    let table = |flags: u8| if flags & 0x80 == 0 { 0 } else { 6 << (flags & 7) };
    let mut at = 13 + table(*file.get(10)?);
    let mut result = file.get(..at)?.to_vec();
    // One that was cut short still shows everything up to there, so it ends there.
    while let Some((block, is_needed)) = file.get(at..).and_then(|rest| gif_block(rest, table)) {
        if is_needed {
            result.extend(block);
        }
        at += block.len();
    }
    result.push(0x3B);
    Some(result)
}

/// The first block, and whether the picture needs it. `None` at the end, and for something that is not a whole block.
fn gif_block(rest: &[u8], table: impl Fn(u8) -> usize) -> Option<(&[u8], bool)> {
    let (mut end, is_needed) = match rest {
        [0x2C, ..] => (11 + table(*rest.get(9)?), true),
        // How long a frame is shown, and how often all of them.
        [0x21, 0xF9, ..] => (2, true),
        [0x21, 0xFF, 11, name @ ..] => (2, name.starts_with(b"NETSCAPE2.0") || name.starts_with(b"ANIMEXTS1.0")),
        [0x21, _, ..] => (2, false),
        _ => return None,
    };
    // Pieces with their length in front, up to an empty one.
    loop {
        let length = usize::from(*rest.get(end)?);
        end += 1 + length;
        if length == 0 {
            return Some((rest.get(..end)?, is_needed));
        }
    }
}

fn webp(file: &[u8]) -> Option<Vec<u8>> {
    const NEEDED: [&[u8]; 7] = [b"VP8X", b"VP8 ", b"VP8L", b"ALPH", b"ANIM", b"ANMF", b"ICCP"];
    const HAS_EXIF: u8 = 0x08;
    const HAS_XMP: u8 = 0x04;
    let size = usize::try_from(u32::from_le_bytes(*file.get(4..)?.first_chunk()?)).ok()?;
    let (mut body, mut rest) = (b"WEBP".to_vec(), file.get(12..size.checked_add(8)?)?);
    let mut exif = None;
    while !rest.is_empty() {
        let length = usize::try_from(u32::from_le_bytes(*rest.get(4..)?.first_chunk()?)).ok()?;
        let (chunk, next) = rest.split_at_checked(length.checked_add(8 + length % 2)?)?;
        let name = &chunk[..4];
        if NEEDED.contains(&name) {
            body.extend(chunk);
        } else if name == b"EXIF" {
            exif = Some(&chunk[8..8 + length]);
        }
        rest = next;
    }
    // Only a file with this head can have any of that.
    if body.get(4..8) == Some(b"VP8X") {
        let only = only_orientation(exif);
        let flags = body.get_mut(12)?;
        *flags &= !(HAS_EXIF | HAS_XMP);
        if let Some(only) = only {
            *flags |= HAS_EXIF;
            body.extend([b"EXIF".as_slice(), &(only.len() as u32).to_le_bytes(), &only].concat());
            body.resize(body.len() + only.len() % 2, 0);
        }
    }
    Some([b"RIFF".as_slice(), &(body.len() as u32).to_le_bytes(), &body].concat())
}
