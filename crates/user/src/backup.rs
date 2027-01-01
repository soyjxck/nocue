// SPDX-License-Identifier: GPL-3.0-or-later
//! Everything that a user has set, in one file: the settings of the service, the pictures of its library, and what their keys do.
//!
//! Only one picture is in memory at a time, however large the library is. And nothing in a file is trusted: every length has its limit, there are
//! no paths, the settings go through the same rules as always, and the service looks at each picture as if it had just been chosen.
mod file;
mod restore;

use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::atomic::{AtomicU32, Ordering},
};

use nocue_core::{
    config::{ConfigRules, NoCueConfig},
    ipc::{MediaItem, Request, Response, ServiceClient},
    limit::Stop,
    screen::WallClock,
    store::is_media_id,
};
use nocue_engine::Rules;
use nocue_hands::{Bindings, Job};
use serde::{Deserialize, Serialize};

use crate::user::{Shared, User};
use file::{AROUND, Fault, Kind, MAGIC, MAX_ABOUT, Section};

pub(crate) use restore::restore;
pub use restore::{Parts, Restored};

/// The same as for designs. `is_backup` tells them apart.
pub const BACKUP_EXTENSION: &str = "nocue";
/// To be shown where a backup is made.
pub const BACKUP_NOTICE: &str =
    "The file also holds the texts that your keys type, the paths of your programs and the serial numbers of your devices.";

const VERSION: u32 = 1;
/// As many as the library takes.
const MAX_PICTURES: usize = 256;
const MAX_PICTURE_NAME: usize = 150;

const DAMAGED: &str = "This backup is damaged or incomplete. Choose another one.";
const NO_BACKUP: &str = "This is not a noCUE backup. Choose a file that ends in .nocue.";
const DESIGN: &str = "This file holds a design for a screen, not a backup. Open it where you choose what a screen shows.";
const NEWER: &str = "This backup was made with a newer version of noCUE. Update noCUE to use it.";
const UNREADABLE: &str = "This file cannot be read. Check that the drive is there, then try again.";
const STOPPED: &str = "Stopped. Nothing has changed.";
const ODD_ANSWER: &str = "The noCUE service gave an answer that this app does not know. Update noCUE.";

#[derive(Serialize, Deserialize)]
struct Head {
    version: u32,
    #[serde(default)]
    made: String,
    #[serde(default)]
    program: String,
    #[serde(default, rename = "matchedCooling", skip_serializing_if = "Vec::is_empty")]
    matched_cooling: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct About {
    id: String,
    name: String,
}

/// How a backup went that is whole now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    pub pictures: usize,
    /// What is missing in it, for the user.
    pub problems: Vec<String>,
}

/// What a backup holds, for the user to choose from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    /// By the clock on the wall, for example "2026-12-30 09:15".
    pub made: String,
    /// The version of noCUE that has made it.
    pub program: String,
    /// The user's own.
    pub profiles: usize,
    /// Of fans.
    pub groups: usize,
    pub scenes: usize,
    pub pictures: usize,
    /// With settings of their own.
    pub devices: usize,
    /// With a job.
    pub keys: usize,
    /// The programs, files and web pages that these keys open. The user should see them first: a file can come from anybody.
    pub opens: Vec<String>,
    /// What cannot be restored from it, for the user.
    pub problems: Vec<String>,
}

/// A backup that has been looked through from its beginning to its end. Its pictures are still in the file.
pub struct Backup {
    file: File,
    settings: NoCueConfig,
    /// Scenes whose fan and pump rules the converter compared with iCUE.
    matched_cooling: Vec<String>,
    /// `None` if nobody could read them when it was made.
    keys: Option<Bindings>,
    pictures: Vec<Picture>,
    contents: Contents,
}

struct Picture {
    id: String,
    name: String,
    /// Where its section begins.
    place: u64,
    bytes: u64,
}

impl User {
    /// Puts everything into one file. An old one of that name stays until the new one is whole. `progress`: how many pictures are done, and of how
    /// many. Takes a while, so never call it on the UI thread. Errors are for the user.
    pub fn save_backup(&self, path: &Path, stop: &Stop, progress: &mut dyn FnMut(usize, usize)) -> Result<Saved, String> {
        save(&self.shared, path, stop, progress)
    }

    /// Brings back some of it, or all. If anything goes wrong, everything is as it was before. Never call it on the UI thread.
    pub fn restore(&self, backup: &Backup, parts: Parts, stop: &Stop, progress: &mut dyn FnMut(usize, usize)) -> Result<Restored, String> {
        restore(&self.shared, backup, parts, stop, progress)
    }

    /// Restore only if the settings and any key assignments to be replaced are still the ones reviewed in the app.
    pub fn restore_checked(
        &self,
        backup: &Backup,
        parts: Parts,
        settings: &NoCueConfig,
        keys: Option<&Bindings>,
        stop: &Stop,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<Restored, String> {
        restore::checked(&self.shared, backup, parts, Some((settings, keys)), stop, progress)
    }
}

/// Whether this file is a backup. A design has the same extension.
pub fn is_backup(path: &Path) -> bool {
    let mut start = [0; MAGIC.len()];
    File::open(path).and_then(|mut file| file.read_exact(&mut start)).is_ok() && start == MAGIC
}

fn settings(client: &dyn ServiceClient) -> Result<NoCueConfig, String> {
    match client.call(Request::Config, None)? {
        (Response::Config(config), _) => Ok(config),
        _ => Err(ODD_ANSWER.into()),
    }
}

fn library(client: &dyn ServiceClient) -> Result<Vec<MediaItem>, String> {
    match client.call(Request::ListMedia, None)? {
        (Response::Media(items), _) => Ok(items),
        _ => Err(ODD_ANSWER.into()),
    }
}

fn picture(client: &dyn ServiceClient, id: &str) -> Result<Vec<u8>, String> {
    client.call(Request::GetMedia { id: id.into() }, None)?.1.ok_or_else(|| ODD_ANSWER.into())
}

/// Whether a refusal was about this one thing, and not about everything.
fn is_there(client: &dyn ServiceClient) -> bool {
    client.call(Request::Info, None).is_ok()
}

fn not_saved(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => "There is not enough space for the backup. Choose another drive.",
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => "noCUE may not write to this folder. Choose another one.",
        _ => "The backup could not be saved. Check that the drive is there, then try again.",
    }
    .into()
}

// A fan action is a single decision tied to live PSU readings. A restore can
// happen in the very same session, before a pending action has been consumed.
fn without_fan_actions(mut config: NoCueConfig) -> NoCueConfig {
    for device in config.devices.values_mut() {
        device.options.remove("psu.fanAction");
    }
    for scene in &mut config.scenes {
        for options in scene.options.values_mut() {
            options.remove("psu.fanAction");
        }
    }
    config
}

pub(crate) fn save(shared: &Shared, path: &Path, stop: &Stop, progress: &mut dyn FnMut(usize, usize)) -> Result<Saved, String> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let client = &*shared.client;
    let (config, pictures) = (without_fan_actions(settings(client)?), library(client)?);
    let mut name = path.file_name().ok_or("Choose a name for the backup.")?.to_owned();
    name.push(format!(".{}-{}.tmp", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed)));
    let new = path.with_file_name(name);
    let file = OpenOptions::new().write(true).create_new(true).open(&new).map_err(|error| not_saved(&error))?;
    let done = write(shared, file, &config, &pictures, stop, progress);
    let done = done.and_then(|saved| fs::rename(&new, path).map(|()| saved).map_err(|error| not_saved(&error)));
    if done.is_err() {
        let _ = fs::remove_file(new);
    }
    done
}

fn write(
    shared: &Shared,
    file: File,
    config: &NoCueConfig,
    pictures: &[MediaItem],
    stop: &Stop,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Saved, String> {
    let client = &*shared.client;
    let mut saved = Saved::default();
    let mut to = BufWriter::new(file);
    to.write_all(MAGIC).map_err(|error| not_saved(&error))?;
    let mut put = |kind, parts: &[&[u8]]| file::write(&mut to, kind, parts).map_err(|error| not_saved(&error));
    let json = |text: serde_json::Result<Vec<u8>>| text.map_err(|error| not_saved(&error.into()));

    let WallClock { year, month, day, hour, minute, .. } = shared.desktop.clock();
    let made = format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}");
    let head = Head { version: VERSION, made, program: env!("CARGO_PKG_VERSION").into(), matched_cooling: Vec::new() };
    put(Kind::Head, &[&json(serde_json::to_vec(&head))?])?;
    put(Kind::Settings, &[Rules.to_json(config).as_bytes()])?;
    match &shared.keys {
        Some(keys) => put(Kind::Keys, &[&json(serde_json::to_vec(&*keys.jobs()))?])?,
        None => saved.problems.push("What your keys do could not be read, so it is not in the backup.".into()),
    }
    for (done, item) in pictures.iter().enumerate() {
        progress(done, pictures.len());
        if stop.is_requested() {
            return Err(STOPPED.into());
        }
        match picture(client, &item.id) {
            Ok(content) => {
                let about = json(serde_json::to_vec(&About { id: item.id.clone(), name: item.name.clone() }))?;
                let length = u32::try_from(about.len()).unwrap_or(u32::MAX).to_le_bytes();
                put(Kind::Picture, &[&length, &about, &content])?;
                saved.pictures += 1;
            }
            Err(reason) if !is_there(client) => return Err(reason),
            Err(_) => saved.problems.push(format!("The picture \"{}\" could not be read, so it is not in the backup.", item.name)),
        }
    }
    progress(pictures.len(), pictures.len());
    put(Kind::End, &[])?;
    let file = to.into_inner().map_err(|error| not_saved(error.error()))?;
    file.sync_all().map_err(|error| not_saved(&error))?;
    Ok(saved)
}

impl Backup {
    /// Looks through all of it, so that nothing is brought back from a damaged one. Takes a while if it has many pictures, so never call it on
    /// the UI thread. Errors are for the user.
    pub fn open(path: &Path, stop: &Stop) -> Result<Self, String> {
        let file = File::open(path).map_err(|_| UNREADABLE)?;
        Self::look_through(file, stop).map_err(|refusal| match refusal {
            Refusal::Text(text) => text,
            Refusal::Fault(Fault::Damaged) => DAMAGED.into(),
            Refusal::Fault(Fault::Stopped) => STOPPED.into(),
            Refusal::Fault(Fault::Disk) => UNREADABLE.into(),
        })
    }

    pub fn contents(&self) -> &Contents {
        &self.contents
    }

    /// An empty key list clears assignments. A missing list leaves them alone.
    pub fn has_keys(&self) -> bool {
        self.keys.is_some()
    }

    /// This untrusted label only narrows the proposed restore. The file still needs full validation and confirmation.
    pub fn is_migration(&self) -> bool {
        self.contents.program == "noCUE iCUE migration"
    }

    /// What the desktop offers after reviewing this file. Program and macro imports are always opt-in.
    pub fn review_parts(&self, keys: bool) -> Parts {
        let keys = keys && self.has_keys();
        if self.is_migration() { Parts { scenes: true, keys, ..Parts::default() } } else { Parts { keys, ..Parts::ALL } }
    }

    pub fn scene_names(&self) -> impl Iterator<Item = &str> {
        self.settings.scenes.iter().map(|scene| scene.name.as_str())
    }

    fn look_through(file: File, stop: &Stop) -> Result<Self, Refusal> {
        let mut from = BufReader::new(&file);
        let mut start = [0; MAGIC.len()];
        match from.read_exact(&mut start) {
            Ok(()) if start == MAGIC => {}
            Ok(()) if start.starts_with(b"noCUE design") => return Err(DESIGN.to_owned().into()),
            Err(error) if error.kind() != io::ErrorKind::UnexpectedEof => return Err(Fault::Disk.into()),
            _ => return Err(NO_BACKUP.to_owned().into()),
        }
        let is_stopped = || stop.is_requested();
        let mut place = MAGIC.len() as u64;
        let (mut head, mut settings, mut keys, mut pictures) = (None, None, None, Vec::new());
        let mut contents = Contents::default();
        loop {
            let section = Section::next(&mut from)?;
            let (kind, length) = (section.kind, section.length);
            // What the first one says decides whether anybody here understands the others. And there is one of each, except for pictures.
            let is_twice = kind == Kind::Settings && settings.is_some() || kind == Kind::Keys && keys.is_some();
            if (kind == Kind::Head) != head.is_none() || is_twice {
                return Err(Fault::Damaged.into());
            }
            let keep = if kind == Kind::Picture { 4 + MAX_ABOUT } else { usize::MAX };
            let content = section.read(&mut from, keep, &is_stopped)?;
            match kind {
                Kind::Head => {
                    let Head { version, made, program, matched_cooling } = serde_json::from_slice(&content).map_err(|_| Fault::Damaged)?;
                    if version > VERSION {
                        return Err(NEWER.to_owned().into());
                    }
                    contents.made = line(&made, 40);
                    contents.program = line(&program, 40);
                    head = Some(matched_cooling);
                }
                Kind::Settings => {
                    let json = std::str::from_utf8(&content).map_err(|_| Fault::Damaged)?;
                    settings = Some(without_fan_actions(Rules.parse(json)?));
                }
                Kind::Keys => {
                    let read = Bindings::from_json(&content);
                    let lost = count(&content).saturating_sub(jobs(&read).count());
                    if lost > 0 {
                        contents.problems.push(format!("{lost} of its keys have a job that this version of noCUE does not know."));
                    }
                    keys = Some(read);
                }
                Kind::Picture => {
                    let (about, start) = about(&content).ok_or(Fault::Damaged)?;
                    // Only what the library itself gives out can be meant by a screen.
                    if !is_media_id(&about.id) || pictures.len() >= MAX_PICTURES {
                        return Err(Fault::Damaged.into());
                    }
                    let bytes = length.checked_sub(start as u64).filter(|bytes| *bytes > 0).ok_or(Fault::Damaged)?;
                    pictures.push(Picture { id: about.id, name: file_name(&about.name), place, bytes });
                }
                Kind::End => break,
            }
            place += AROUND + length;
        }
        let settings: NoCueConfig = settings.ok_or(Fault::Damaged)?;
        match &keys {
            Some(keys) => {
                contents.keys = jobs(keys).count();
                let targets = jobs(keys).filter_map(|job| if let Job::Open(target) = job { Some(target.clone()) } else { None });
                contents.opens = targets.collect::<BTreeSet<_>>().into_iter().collect();
            }
            None => contents.problems.push("It does not say what your keys did, so they stay as they are.".into()),
        }
        contents.profiles = settings.cooling.profiles.len();
        contents.groups = settings.groups.len();
        contents.scenes = settings.scenes.len();
        contents.devices = settings.devices.len();
        contents.pictures = pictures.len();
        drop(from);
        let matched_cooling = head.ok_or(Fault::Damaged)?;
        Ok(Self { file, settings, keys, pictures, contents, matched_cooling })
    }

    /// Reads one picture, once more with its checksum: somebody may have written to the file in the meantime.
    fn read(&self, picture: &Picture) -> Result<Vec<u8>, String> {
        let read = || {
            let mut from = &self.file;
            from.seek(SeekFrom::Start(picture.place))?;
            let section = Section::next(&mut from)?;
            if section.kind != Kind::Picture {
                return Err(Fault::Damaged);
            }
            let mut content = section.read(&mut from, usize::MAX, &|| false)?;
            let (_, start) = about(&content).filter(|(about, _)| about.id == picture.id).ok_or(Fault::Damaged)?;
            content.drain(..start);
            Ok(content)
        };
        read().map_err(|fault| if let Fault::Disk = fault { UNREADABLE.into() } else { DAMAGED.into() })
    }
}

enum Refusal {
    Fault(Fault),
    Text(String),
}

impl From<Fault> for Refusal {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

impl From<String> for Refusal {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

/// What the beginning of a picture's section says about it, and where the picture itself begins.
fn about(content: &[u8]) -> Option<(About, usize)> {
    let (length, rest) = content.split_first_chunk()?;
    let length = usize::try_from(u32::from_le_bytes(*length)).ok().filter(|length| *length <= MAX_ABOUT)?;
    Some((serde_json::from_slice(rest.get(..length)?).ok()?, 4 + length))
}

fn jobs(keys: &Bindings) -> impl Iterator<Item = &Job> {
    keys.scenes.values().chain([&keys.usual]).flat_map(|layer| layer.values()).flat_map(|keys| keys.values())
}

/// How many jobs there would be if all of them could be read.
fn count(json: &[u8]) -> usize {
    let layer = |layer: &serde_json::Value| -> usize {
        layer.as_object().map_or(0, |devices| devices.values().map(|keys| keys.as_object().map_or(1, |keys| keys.len())).sum())
    };
    let Ok(all) = serde_json::from_slice::<serde_json::Value>(json) else { return 0 };
    let of_scenes = all.get("scenes").and_then(|scenes| scenes.as_object()).map_or(0, |scenes| scenes.values().map(layer).sum());
    all.get("usual").map_or(0, layer).saturating_add(of_scenes)
}

fn line(text: &str, longest: usize) -> String {
    text.trim().chars().filter(|c| !c.is_control()).take(longest).collect()
}

/// As the library takes it.
fn file_name(name: &str) -> String {
    let name: String = line(name, MAX_PICTURE_NAME)
        .chars()
        .map(|c| if matches!(c, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '\\' | '/') { '_' } else { c })
        .collect();
    if name.chars().all(|c| c == '.' || c.is_whitespace()) { "Picture".into() } else { name }
}

#[cfg(test)]
mod tests;
