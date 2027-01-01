// SPDX-License-Identifier: GPL-3.0-or-later
//! What travels through the pipe.
//!
//! First each side greets the other with eight bytes: "noCUE", a zero, and the version of the protocol. That much never changes, so any
//! two versions can find out that they do not match. Then come messages: a head of twelve bytes with the kind, the length of the JSON
//! and the length of the picture, followed by the JSON and by the picture as it is. Numbers are little endian.

use std::{
    io,
    time::{Duration, Instant},
};

use nocue_core::ipc::{MAX_MEDIA_BYTES, MAX_MESSAGE_BYTES, Request};

use crate::pipe::{Reader, Writer};

/// Goes up with every change that an older version would not understand.
// Version 3 adds scene conditions, text options and checked backup operations.
// A v2 client cannot preserve those settings across edits.
// Version 4 adds fan RPM targets, temporary calibration and typed device adjustments.
pub const VERSION: u16 = 4;

/// A profile written as `{}`, or as `[]`, takes a hundred times as much memory as text. No settings that fit in a message need this many.
const MAX_OBJECTS: usize = 30_000;

const MARK: [u8; 6] = *b"noCUE\0";
const HEAD: usize = 12;
const PIECE: usize = 64 * 1024;

fn rubbish() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub fn write_greeting(writer: &mut Writer, version: u16, until: Instant) -> io::Result<()> {
    writer.write_all(&[&MARK[..], &version.to_le_bytes()].concat(), until)
}

/// The version the other side speaks. An error when it is not noCUE at all.
pub fn read_greeting(reader: &mut Reader, until: Instant) -> io::Result<u16> {
    let (mut mark, mut version) = ([0; 6], [0; 2]);
    reader.read_exact(&mut mark, Some(until))?;
    if mark != MARK {
        return Err(rubbish());
    }
    reader.read_exact(&mut version, Some(until))?;
    Ok(u16::from_le_bytes(version))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Request = 1,
    Reply = 2,
    State = 3,
    Config = 4,
    /// A key for an app that has said that it presses keys.
    Key = 5,
}

/// Checked: both lengths are within their limits.
pub struct Head {
    pub kind: Kind,
    pub text: usize,
    pub file: usize,
}

impl Head {
    fn parse(bytes: [u8; HEAD]) -> Option<Self> {
        let [k0, k1, k2, k3, t0, t1, t2, t3, f0, f1, f2, f3] = bytes;
        let kind = match u32::from_le_bytes([k0, k1, k2, k3]) {
            1 => Kind::Request,
            2 => Kind::Reply,
            3 => Kind::State,
            4 => Kind::Config,
            5 => Kind::Key,
            _ => return None,
        };
        let text = usize::try_from(u32::from_le_bytes([t0, t1, t2, t3])).ok()?;
        let file = usize::try_from(u32::from_le_bytes([f0, f1, f2, f3])).ok()?;
        ((1..=MAX_MESSAGE_BYTES).contains(&text) && file <= MAX_MEDIA_BYTES).then_some(Self { kind, text, file })
    }
}

/// Waits for a message to begin, at most `quiet` if that is given. From its first byte on the head has to arrive within `time`.
pub fn read_head(reader: &mut Reader, quiet: Option<Duration>, time: Duration) -> io::Result<Head> {
    let mut bytes = [0; HEAD];
    let (first, rest) = bytes.split_at_mut(1);
    reader.read_exact(first, quiet.map(|quiet| Instant::now() + quiet))?;
    reader.read_exact(rest, Some(Instant::now() + time))?;
    Head::parse(bytes).ok_or_else(rubbish)
}

/// `length` comes from a checked head. Memory that Windows does not have is an error here, not the end of the program.
pub fn read_part(reader: &mut Reader, length: usize, until: Instant) -> io::Result<Vec<u8>> {
    let mut part = Vec::new();
    part.try_reserve_exact(length).map_err(|_| io::ErrorKind::OutOfMemory)?;
    while part.len() < length {
        let had = part.len();
        part.resize(length.min(had + PIECE), 0);
        let count = reader.read(part.get_mut(had..).unwrap_or_default(), Some(until))?;
        part.truncate(had + count);
    }
    Ok(part)
}

/// A message with everything that belongs to it. For the client: the server is trusted to stay within the limits of the head.
pub fn read_message(reader: &mut Reader, quiet: Duration, time: Duration) -> io::Result<(Kind, Vec<u8>, Option<Vec<u8>>)> {
    let head = read_head(reader, Some(quiet), time)?;
    let until = Instant::now() + time;
    let text = read_part(reader, head.text, until)?;
    let file = if head.file == 0 { None } else { Some(read_part(reader, head.file, until)?) };
    Ok((head.kind, text, file))
}

pub fn write_message(writer: &mut Writer, kind: Kind, text: &[u8], file: Option<&[u8]>, until: Instant) -> io::Result<()> {
    let file = file.unwrap_or_default();
    if text.is_empty() || text.len() > MAX_MESSAGE_BYTES || file.len() > MAX_MEDIA_BYTES {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let head = [kind as u32, text.len() as u32, file.len() as u32].map(u32::to_le_bytes);
    writer.write_all(&[head.as_flattened(), text].concat(), until)?;
    writer.write_all(file, until)
}

pub fn parse_request(text: &[u8]) -> Option<Request> {
    if text.iter().filter(|&&byte| matches!(byte, b'{' | b'[')).count() > MAX_OBJECTS {
        return None;
    }
    serde_json::from_slice(text).ok()
}
