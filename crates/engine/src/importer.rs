// SPDX-License-Identifier: GPL-3.0-or-later
//! The only part of this crate that touches files. They are opened for reading only, and in a way that does not disturb a running iCUE:
//! on Windows, Rust lets other programs read, write and delete a file that it has open.
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

use nocue_core::{
    import::{IcueImage, IcueImport, IcueImporter},
    ipc::MAX_MEDIA_BYTES,
};

use crate::curves;

/// How many folders below "assets" are searched.
const MAX_DEPTH: usize = 5;

#[derive(Clone, Copy, Debug, Default)]
pub struct Importer;

impl Importer {
    pub fn new() -> Self {
        Self
    }
}

impl IcueImporter for Importer {
    fn read(&self, folder: &Path) -> IcueImport {
        let mut notes = Vec::new();
        if !folder.is_dir() {
            notes.push(
                "iCUE's settings were not found on this account. Sign in to Windows as the person who used iCUE and try again.".into(),
            );
            return IcueImport { notes, ..Default::default() };
        }
        let profiles = curves::read(&folder.join("cooling").join("configurations"), &mut notes);
        let images = pictures(&folder.join("assets"), &mut notes);
        IcueImport { profiles, images, notes }
    }
}

struct Asset {
    path: PathBuf,
    bytes: u64,
    preview: bool,
}

fn pictures(assets: &Path, notes: &mut Vec<String>) -> Vec<IcueImage> {
    let mut files = Vec::new();
    if assets.is_dir() && collect(assets, MAX_DEPTH, &mut files).is_err() {
        notes.push("iCUE's picture folder could not be opened, so its pictures may be missing here. Close iCUE and try again.".into());
    }
    // Previews go first: iCUE also uses them as icons, and a copy of a preview is no picture of its own either.
    files.sort_by_cached_key(|file| (!file.preview, file.path.to_string_lossy().to_uppercase()));

    let mut known = Vec::new();
    let mut images = Vec::new();
    let mut kinds = Vec::new();
    let (mut pictures, mut animations) = (1_u32.., 1_u32..);
    for file in &files {
        let kind = examine(file, &mut known).unwrap_or(Kind::Unreadable);
        let name = match kind {
            Kind::Still => pictures.next().map(|n| format!("iCUE picture {n}")),
            Kind::Gif => animations.next().map(|n| format!("iCUE animation {n}")),
            _ => None,
        };
        images.extend(name.map(|name| IcueImage { name, path: file.path.clone(), bytes: file.bytes }));
        kinds.push(kind);
    }
    let tell = |kind: Kind, one: &str, several: &str, what: &str| match kinds.iter().filter(|k| **k == kind).count() {
        0 => None,
        1 => Some(format!("1 {one} {what}")),
        n => Some(format!("{n} {several} {what}")),
    };
    notes.extend(tell(Kind::Unreadable, "picture", "pictures", "could not be opened. Close iCUE and try again."));
    let too_large = "left out for being over 32 MB. Add a smaller copy in noCUE instead.";
    notes.extend(tell(Kind::TooLarge, "picture was", "pictures were", too_large));
    let video = "left out, because the pump screen only shows pictures and animated GIFs.";
    notes.extend(tell(Kind::Video, "video was", "videos were", video));
    images
}

/// All files whose name has no extension. Links are not followed, so this cannot go round in circles or leave the folder.
fn collect(folder: &Path, deeper: usize, files: &mut Vec<Asset>) -> io::Result<()> {
    let mut result = Ok(());
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            // One folder that cannot be opened must not hide the others.
            if let Some(deeper) = deeper.checked_sub(1) {
                result = collect(&entry.path(), deeper, files).and(result);
            }
        } else if !entry.file_name().as_encoded_bytes().contains(&b'.') {
            files.push(Asset { bytes: entry.metadata()?.len(), preview: is_preview(&entry.file_name()), path: entry.path() });
        }
    }
    result
}

fn is_preview(name: &OsStr) -> bool {
    name.to_string_lossy().to_lowercase().ends_with("_preview")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Still,
    Gif,
    Video,
    TooLarge,
    Unreadable,
    /// No picture at all, or one that is there already.
    Nothing,
}

/// What a file is good for. Remembers every picture, to know its copies.
fn examine<'a>(file: &'a Asset, known: &mut Vec<&'a Asset>) -> io::Result<Kind> {
    let kind = kind_of(&file.path)?;
    if !matches!(kind, Kind::Still | Kind::Gif) {
        return Ok(kind);
    }
    if file.bytes > MAX_MEDIA_BYTES as u64 {
        return Ok(Kind::TooLarge);
    }
    for other in known.iter().filter(|other| other.bytes == file.bytes) {
        if same_content(&other.path, &file.path)? {
            return Ok(Kind::Nothing);
        }
    }
    known.push(file);
    Ok(if file.preview { Kind::Nothing } else { kind })
}

/// iCUE's pictures have no extension. Their first bytes tell what they are.
fn kind_of(path: &Path) -> io::Result<Kind> {
    let mut start = Vec::new();
    File::open(path)?.take(12).read_to_end(&mut start)?;
    Ok(match start.as_slice() {
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Kind::Gif,
        [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] | [0xFF, 0xD8, 0xFF, ..] => Kind::Still,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => Kind::Still,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'A', b'V', b'I', b' '] => Kind::Video,
        // MP4, then WebM.
        [_, _, _, _, b'f', b't', b'y', b'p', ..] | [0x1A, 0x45, 0xDF, 0xA3, ..] => Kind::Video,
        _ => Kind::Nothing,
    })
}

/// Files of the same size mostly differ within the first few bytes, so this rarely reads much.
fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (BufReader::new(File::open(a)?), BufReader::new(File::open(b)?));
    loop {
        let (left, right) = (a.fill_buf()?, b.fill_buf()?);
        let count = left.len().min(right.len());
        if count == 0 {
            return Ok(left.is_empty() && right.is_empty());
        }
        if left.get(..count) != right.get(..count) {
            return Ok(false);
        }
        a.consume(count);
        b.consume(count);
    }
}
