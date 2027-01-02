// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/cc/cc.go transfer, read, write, writeColor; lsh/lsh.go transfer, read;
// slipstreamV2/slipstreamV2.go read, transfer; virtuosoWU/virtuosoWU.go transfer (GPL-3.0-or-later).
// OpenLinkHub src/devices/m55/m55.go writeColor; k70core/k70core.go writeColorBuffer, writeKeyAssignment (GPL-3.0-or-later).
// Deliberately independent of the driver's encoder and decoder.
use crate::Firmware;
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    V1,
    Link,
    Session,
    ReportId,
}

#[derive(Default)]
struct Open {
    file: u16,
    cursor: usize,
    left: usize,
    data: Vec<u8>,
}

// OpenLinkHub src/devices/{hs80maxW,voidV2W,virtuosomaxW}/*.go writeColor (GPL-3.0-or-later).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RgbLength {
    WithType,
    DataOnly,
}

/// One target, including devices behind a receiver. File images include data type bytes, when present.
/// An absent property answers 05. Firmware settings keep their initial width on writes.
pub struct Target {
    pub rgb_length: RgbLength,
    /// The typed RGB variant of file 01 instead of plain colour planes.
    pub rgb_file_01: bool,
    pub mode: u8,
    pub properties: BTreeMap<u16, Vec<u8>>,
    pub files: BTreeMap<u16, Vec<u8>>,
    pub kept_writes: usize,
    pub writes: Vec<(u16, Vec<u8>)>,
    pub timeout: Option<Duration>,
    pub silent: bool,
    pub allow_external_ports: bool,
    pub refuse_mode: bool,
    /// Some devices acknowledge a redundant close. Others reject it with status 06.
    pub strict_close: bool,
    /// Opaque bytes before the little-endian size. None models a length-first reply.
    pub file_info_prefix: Option<[u8; 2]>,
    pub commits: usize,
    last: Duration,
    handles: [Option<Open>; 3],
}

impl Default for Target {
    fn default() -> Self {
        Self {
            mode: 1,
            rgb_length: RgbLength::WithType,
            rgb_file_01: false,
            properties: BTreeMap::from([(0x13, vec![2, 0, 19, 0])]),
            files: BTreeMap::new(),
            kept_writes: 0,
            writes: vec![],
            timeout: None,
            silent: false,
            allow_external_ports: false,
            refuse_mode: false,
            strict_close: true,
            file_info_prefix: Some([0xa4, 0x39]),
            commits: 0,
            last: Duration::ZERO,
            handles: Default::default(),
        }
    }
}
fn padding(data: &[u8]) {
    assert!(data.iter().all(|&v| v == 0), "unexpected trailing bytes {data:x?}");
}
fn word(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

impl Target {
    pub fn open_file(&self, handle: u8) -> Option<u16> {
        self.handles.get(usize::from(handle))?.as_ref().map(|slot| slot.file)
    }

    fn tick(&mut self, now: Duration) {
        if self.timeout.is_some_and(|t| now.saturating_sub(self.last) >= t) {
            self.mode = 1;
            self.handles = Default::default();
        }
    }
    fn execute(&mut self, q: &[u8], reply: &mut [u8]) -> Result<(), u8> {
        match q[0] {
            1 => {
                let prop = word(&q[1..]);
                if prop == 3 {
                    assert!(matches!(q[3], 1 | 2 | 6), "forbidden device mode");
                    padding(&q[4..]);
                    if !self.refuse_mode {
                        self.mode = q[3];
                        self.handles = Default::default();
                    }
                } else {
                    assert!(!matches!(prop, 0x11..=0x15), "forbidden identity or firmware property");
                    if prop == 0xd4 {
                        assert!(matches!(q[3], 0 | 2), "invalid microphone indicator value");
                    }
                    let v = self.properties.get_mut(&prop).ok_or(5)?;
                    let n = v.len();
                    padding(&q[3 + n..]);
                    v.copy_from_slice(&q[3..3 + n]);
                    self.kept_writes += 1;
                }
            }
            2 => {
                padding(&q[3..]);
                let id = word(&q[1..]);
                if id == 3 {
                    reply[0] = self.mode;
                } else {
                    let v = self.properties.get(&id).ok_or(5)?;
                    reply[..v.len()].copy_from_slice(v);
                }
            }
            0x12 => padding(&q[1..]),
            0x1b => {
                assert_eq!(q[1], 1);
                padding(&q[6..]);
            }
            0x15 => {
                assert!(self.allow_external_ports, "unexpected stored commit");
                assert_eq!(q[1], 1);
                padding(&q[2..]);
                self.commits += 1;
            }
            0xb | 0xc | 0x16 => panic!("forbidden storage or firmware command"),
            0xd => {
                let id = word(&q[2..]);
                padding(&q[4..]);
                assert!(!matches!(id, 3 | 5 | 6), "forbidden firmware or radio file");
                assert!(self.allow_external_ports || id != 0x1e, "forbidden port table");
                if self.mode == 1 && id != 0x24 {
                    return Err(3);
                }
                let slot = &mut self.handles[usize::from(q[1])];
                if slot.is_some() {
                    return Err(3);
                }
                *slot = Some(Open { file: id, ..Default::default() });
            }
            5 => {
                assert_eq!(q[1], 1);
                padding(&q[5..]);
                // Some clients repeat the file number, others close only the handle.
                let file = word(&q[3..]);
                if self.mode == 1 && file != 0x24 && !self.files.contains_key(&0x24) {
                    return Err(3);
                }
                if self.handles[usize::from(q[2])].take().is_none() && self.strict_close {
                    return Err(6);
                }
            }
            8 | 9 => {
                let slot = self.handles[usize::from(q[1])].as_mut().ok_or(3)?;
                let file = self.files.get(&slot.file).ok_or(3)?;
                if word(&q[2..]) != 0 {
                    assert_eq!(word(&q[2..]), slot.file);
                }
                padding(&q[4..]);
                if q[0] == 9 {
                    let size = u32::try_from(file.len()).map_err(|_| 3)?;
                    let destination = if let Some(prefix) = self.file_info_prefix {
                        let (header, rest) = reply.split_at_mut_checked(2).ok_or(3)?;
                        header.copy_from_slice(&prefix);
                        rest
                    } else {
                        reply
                    };
                    destination.first_chunk_mut::<4>().ok_or(3)?.copy_from_slice(&size.to_le_bytes());
                } else {
                    let n = reply.len().min(file.len() - slot.cursor);
                    reply[..n].copy_from_slice(&file[slot.cursor..slot.cursor + n]);
                    slot.cursor += n;
                }
            }
            6 | 7 => {
                if self.mode == 1 {
                    return Err(9);
                }
                let slot = self.handles[usize::from(q[1])].as_mut().ok_or(3)?;
                let file = slot.file;
                assert!(
                    matches!(file, 1 | 2 | 0x10 | 0x18 | 0x22 | 0x2e) || (matches!(file, 0x1d | 0x1e | 0x37) && self.allow_external_ports),
                    "forbidden file write {file:x}"
                );
                let bytes = if q[0] == 6 {
                    assert_eq!(slot.left, 0);
                    slot.left = u32::from_le_bytes(q[2..6].try_into().unwrap()) as usize;
                    if file == 0x22 || (file == 1 && self.rgb_file_01) {
                        if file == 0x22 && self.rgb_length == RgbLength::DataOnly {
                            slot.left += 2;
                        }
                        if slot.left % 3 != 2 {
                            slot.left = 0;
                            return Err(1);
                        }
                    }
                    assert!((1..=65535).contains(&slot.left));
                    slot.data.clear();
                    &q[6..]
                } else {
                    assert_ne!(slot.left, 0);
                    &q[2..]
                };
                let n = slot.left.min(bytes.len());
                slot.data.extend_from_slice(&bytes[..n]);
                slot.left -= n;
                padding(&bytes[n..]);
                if slot.left == 0 {
                    let data = std::mem::take(&mut slot.data);
                    match file {
                        0x18 => {
                            assert_eq!(word(&data), 7);
                            assert_eq!(data.len(), 3 + 4 * usize::from(data[2]));
                            for duty in data[3..].as_chunks::<4>().0 {
                                assert_eq!(duty[1], 0);
                                assert!(duty[2] <= 100);
                                assert_eq!(duty[3], 0);
                            }
                        }
                        1 | 0x22 if file == 0x22 || self.rgb_file_01 => {
                            assert_eq!(word(&data), 0x12);
                            assert_eq!((data.len() - 2) % 3, 0);
                        }
                        0x1d | 0x1e => {
                            assert_eq!(word(&data), file - 0x11);
                            self.kept_writes += 1;
                        }
                        0x37 => {
                            assert_eq!(word(&data), 0x35);
                            assert!((1..=24).contains(&data[2]));
                            assert_eq!(data.len(), 3 + 4 * usize::from(data[2]));
                        }
                        _ => {}
                    }
                    self.files.insert(file, data.clone());
                    self.writes.push((file, data));
                }
            }
            _ => panic!("unexpected command {:02x}", q[0]),
        }
        Ok(())
    }
}

pub struct Bragi {
    format: Format,
    input_len: usize,
    /// Select the echoed request flag instead of a cleared flag in LINK and session fixtures.
    pub echo_request_flag: bool,
    retained: Option<Vec<u8>>,
    pub targets: BTreeMap<u8, Target>,
    pub events: VecDeque<Vec<u8>>,
    pub before_reply: VecDeque<Vec<u8>>,
    pub commands: usize,
    /// One-based index of a command that should be refused.
    pub reject: Option<usize>,
}

impl Bragi {
    pub fn new(format: Format, input_len: usize) -> Self {
        Self {
            format,
            input_len,
            echo_request_flag: false,
            retained: None,
            targets: BTreeMap::from([(0, Target::default())]),
            events: VecDeque::new(),
            before_reply: VecDeque::new(),
            commands: 0,
            reject: None,
        }
    }
    pub fn target(&mut self, n: u8) -> &mut Target {
        self.targets.entry(n).or_default()
    }
    pub fn main(&mut self) -> &mut Target {
        self.target(0)
    }

    /// Reuse the previous reply's payload beyond the bytes written by this command.
    pub fn retain_reply_padding(&mut self) {
        self.retained = Some(vec![0; self.input_len]);
    }
}

impl Firmware for Bragi {
    fn report(&mut self, bytes: &[u8], now: Duration) -> Vec<Vec<u8>> {
        let (n, start, prefix) = match self.format {
            Format::V1 | Format::ReportId => {
                let numbered = self.format == Format::ReportId;
                assert_eq!(bytes[0], if numbered { 2 } else { 0 });
                assert!((8..=15).contains(&bytes[1]));
                let n = bytes[1] - 8;
                (n, 2, vec![u8::from(numbered), n])
            }
            Format::Link | Format::Session => {
                assert_eq!(bytes[0], 0);
                assert_eq!(bytes[2], 1);
                let n = bytes[1];
                let mut prefix = vec![0, n, u8::from(self.echo_request_flag)];
                if self.format == Format::Session {
                    assert!(bytes[3] <= 2);
                    prefix.push(bytes[3]);
                }
                (n, prefix.len(), prefix)
            }
        };
        let Some(target) = self.targets.get_mut(&n) else { return vec![] };
        if target.silent {
            return vec![];
        }
        target.tick(now);
        target.last = now;
        let mut reply = self.retained.clone().unwrap_or_else(|| vec![0; self.input_len]);
        reply[..start].copy_from_slice(&prefix);
        reply[start] = bytes[start];
        reply[start + 1] = 0;
        self.commands += 1;
        if self.reject == Some(self.commands) {
            reply[start + 1] = 3;
        } else if let Err(status) = target.execute(&bytes[start..], &mut reply[start + 2..]) {
            reply[start + 1] = status;
        }
        if let Some(previous) = &mut self.retained {
            previous.copy_from_slice(&reply);
        }
        let mut answers: Vec<_> = self.before_reply.drain(..).collect();
        answers.push(reply);
        answers
    }
    fn tick(&mut self, now: Duration) -> Vec<Vec<u8>> {
        for target in self.targets.values_mut() {
            target.tick(now);
        }
        self.events.drain(..).collect()
    }
}
