// SPDX-License-Identifier: GPL-3.0-or-later
//! Equalizer APO reads config.txt on change. Own only one delimited final section,
//! scoped to one playback GUID. Never install an APO or change Windows device settings.
use nocue_headset::equalizer::Preset;
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{Endpoint, label, native, prompt};

const LIMIT: usize = 1024 * 1024;
const BEGIN: &str = "\r\n# noCUE system EQ begin v1\r\n";
const END: &str = "# noCUE system EQ end ";
const DAMAGED: &str = "The noCUE section was edited, moved or duplicated. Check config.txt and your backup first.";
const CHANGED: &str = "The configuration changed. Close other editors and review the current settings again.";
const MISSING: &str = "Equalizer APO was not found. Enable it for your headset and check the installation folder.";

/// Do not use the friendly name as a Device pattern. It may be shared with another
/// endpoint and can contain Equalizer APO syntax.
fn guid(text: &str) -> Result<String, String> {
    let invalid = "Windows did not report a unique playback GUID.";
    let value = text.strip_prefix('{').and_then(|v| v.strip_suffix('}')).ok_or(invalid)?;
    if value.len() != 36
        || !value.bytes().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == b'-' } else { c.is_ascii_hexdigit() })
        || value.bytes().all(|c| c == b'-' || c == b'0')
    {
        return Err(invalid.into());
    }
    Ok(text.to_ascii_lowercase())
}

struct Section<'a> {
    guid: String,
    preset: &'a str,
    name: &'a str,
}

impl<'a> Section<'a> {
    fn new(device: &str, text: &'a str) -> Result<Self, String> {
        let preset = Preset::parse(text)?;
        if preset.attenuated_bands().iter().all(|&level| level == 0.0) {
            return Err("This preset has no effective EQ. Use --system-off to remove the filters.".into());
        }
        Ok(Self { guid: guid(device)?, preset: text, name: preset.name })
    }

    fn render(&self) -> String {
        // parse() has already matched every command against the numeric preset.
        let mut out = format!("{BEGIN}Device: {}\r\n", self.guid);
        for line in self.preset.lines() {
            out.push_str(line);
            out.push_str("\r\n");
        }
        // Catch accidental edits even when the new GUID or preset is valid.
        // FNV-1a is only an edit check. Always parse the commands independently.
        let check = out.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, b| (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
        out.push_str(&format!("{END}{check:016x}\r\n"));
        out
    }
}

fn inspect(config: &str) -> Result<(&str, Option<Section<'_>>), String> {
    if config.len() > LIMIT || config.contains('\0') {
        return Err("Use a UTF-8 Equalizer APO configuration of 1 MiB or less.".into());
    }
    let (base, rest) = config.split_once(BEGIN).unwrap_or((config, ""));
    if base.contains("# noCUE system EQ") || base.contains("# noCUE headset v1") {
        return Err(DAMAGED.into());
    }
    if base.len() == config.len() {
        return Ok((base, None));
    }
    let (body, _) = rest.rsplit_once(END).ok_or(DAMAGED)?;
    let (device, text) = body.strip_prefix("Device: ").and_then(|v| v.split_once("\r\n")).ok_or(DAMAGED)?;
    let section = Section::new(device, text).map_err(|_| DAMAGED)?;
    if !config.strip_prefix(base).is_some_and(|tail| tail == section.render()) {
        return Err(DAMAGED.into());
    }
    Ok((base, Some(section)))
}

fn plain(path: &Path, folder: bool) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|_| MISSING)?;
    // Equalizer APO has an existing installation folder and regular UTF-8 config.
    if (meta.file_attributes() & 0x400) != 0 || !(if folder { meta.is_dir() } else { meta.is_file() }) {
        return Err("Choose a local installation without redirected files or folders.".into());
    }
    Ok(())
}

fn location() -> Result<PathBuf, String> {
    let root = std::env::var_os("ProgramFiles").map(PathBuf::from).ok_or(MISSING)?.join("EqualizerAPO");
    if !root.is_absolute() {
        return Err(MISSING.into());
    }
    plain(&root, true)?;
    plain(&root.join("Editor.exe"), false)?;
    let folder = root.join("config");
    plain(&folder, true)?;
    Ok(folder.join("config.txt"))
}

fn read(path: &Path) -> Result<(File, String), String> {
    plain(path, false)?;
    // Keep this handle across replacement. Deny concurrent writers while allowing
    // Windows to rename the old file into the recovery copy.
    let file = File::options().read(true).share_mode(1 | 4).open(path).map_err(|_| CHANGED)?;
    let mut text = String::new();
    (&file).take(LIMIT as u64 + 1).read_to_string(&mut text).map_err(|_| "Cannot read config.txt as UTF-8.")?;
    if text.len() > LIMIT {
        return Err("The configuration exceeds 1 MiB.".into());
    }
    Ok((file, text))
}

fn commit(path: &Path, before: &str, after: &str) -> Result<PathBuf, String> {
    inspect(after)?;
    let (_original, current) = read(path)?;
    if current != before {
        return Err(CHANGED.into());
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| "Check the system clock.")?.as_nanos();
    let key = format!("noCUE-{stamp}-{}", std::process::id());
    let temp = path.with_file_name(format!("{key}.tmp"));
    let backup = path.with_file_name(format!("{key}.bak"));
    if backup.try_exists().map_err(|e| e.to_string())? {
        return Err("A recovery file with that name already exists.".into());
    }
    let mut staged = File::options()
        .create_new(true)
        .write(true)
        .open(&temp)
        .map_err(|_| "Cannot stage the EQ. Check write access to the Equalizer APO configuration folder.")?;
    let saved = staged.write_all(after.as_bytes()).and_then(|()| staged.sync_all());
    drop(staged);
    if saved.is_err() || !read(&temp).is_ok_and(|(_, text)| text == after) || !read(path).is_ok_and(|(_, text)| text == before) {
        let _ = fs::remove_file(&temp);
        return Err(CHANGED.into());
    }
    let recovery = || format!("Could not confirm the update. Check config.txt and {} before retrying.", backup.display());
    native::replace_config(path, &temp, &backup).map_err(|_| recovery())?;
    if !read(path).is_ok_and(|(_, text)| text == after) || !read(&backup).is_ok_and(|(_, text)| text == before) {
        return Err(recovery());
    }
    Ok(backup)
}

pub enum Action<'a> {
    Status,
    Apply(&'a Endpoint, &'a str),
    Off,
}

pub fn run(action: Action<'_>) -> Result<(), String> {
    // Keep another noCUE session from applying EQ while we preview or edit.
    let _guard = if matches!(action, Action::Status) { None } else { Some(native::claim_route()?) };
    let path = location()?;
    let (_, current) = read(&path)?;
    let (base, previous) = inspect(&current)?;
    println!("Equalizer APO configuration: {}", path.display());
    match &previous {
        Some(p) => println!("Current noCUE preset: {}. Playback GUID ending in {}.", p.name, p.guid.chars().skip(31).collect::<String>()),
        None => println!("No managed noCUE filters."),
    }
    let (text, phrase, check) = match action {
        Action::Status => {
            println!("This checks the file only. Check the enabled playback device in Equalizer APO.");
            return Ok(());
        }
        Action::Off if previous.is_none() => return Ok(()),
        Action::Off => (base.to_owned(), "REMOVE", None),
        Action::Apply(device, text) => {
            let section = Section::new(&native::playback_guid(device)?, text)?;
            println!("Apply {} to {} for all shared playback.", section.name, label(&device.name));
            let proposed = format!("{base}{}", section.render());
            (proposed, "APPLY", Some((device, section.guid)))
        }
    };
    if text == current {
        println!("The requested preset is already configured.");
        return Ok(());
    }
    inspect(&text)?;
    println!("Lower the volume and close other EQ editors. Existing filters outside the noCUE section stay active.");
    println!("This changes the shared configuration and keeps a backup beside it. The change persists after exit.");
    if prompt(&format!("Type {phrase} to continue or press Enter to cancel:"))?.trim() != phrase {
        return Ok(());
    }
    if let Some((device, expected)) = check
        && guid(&native::playback_guid(device)?)? != expected
    {
        return Err("The playback device changed. Select it again.".into());
    }
    let backup = commit(&path, &current, &text)?;
    println!("Configuration verified. Recovery file: {}", backup.display());
    println!("Check playback in Equalizer APO. Use --system-off to remove the noCUE filters.");
    Ok(())
}

#[cfg(test)]
mod tests;
