// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs,
    io::{self, Read, Seek},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    ipc::{MAX_MEDIA_BYTES, MediaItem},
    limit::Stop,
    screen::{MediaInfo, MediaLoader},
    store::{Log, MediaLibrary, is_media_id},
};
use serde::{Deserialize, Serialize};

use crate::{DataFolder, files, lock, win};

const READY: &str = ".media";
/// Not complete yet, or left behind by a crash.
const UNFINISHED: &str = ".tmp";

/// Before the picture itself: this mark, the length of the JSON, and the JSON. So every file stands for itself, and there is no list
/// that could get lost or disagree with the files.
const MARK: [u8; 8] = *b"noCUE-1\n";
const MAX_ENTRY: usize = 4096;

/// For other programs that have pictures open when noCUE starts.
const READ_TIME: Duration = Duration::from_secs(5);

const UNAVAILABLE: &str = "The picture library is not available. Check the noCUE installation.";
const LOADING: &str = "The picture library is still being read. Try again in a moment.";
const BAD_NAME: &str = "This file name cannot be used. Rename the picture and try again.";
const BAD_SIZE: &str = "Choose a picture of up to 32 MB.";
const FULL: &str = "The picture library is full. Delete a picture first.";
const BUSY: &str = "noCUE is still checking another picture. Try again in a moment.";
const TOO_LONG: &str = "Checking this picture takes too long. Choose a smaller or shorter one.";
const UNREADABLE: &str = "noCUE cannot read this picture. Save it again or choose another one.";
const STOPPED: &str = "noCUE is stopping, so the picture was not added.";
#[cfg(windows)]
const NOT_SAVED: &str = "The picture could not be saved. Check that there is free space on the Windows drive, then try again.";
#[cfg(target_os = "linux")]
const NOT_SAVED: &str = "The picture could not be saved. Check that there is free space for your home folder, then try again.";
const GONE: &str = "This picture is not in the library any more.";
const NOT_READ: &str = "The picture could not be read from the disk. Try again, or add it again.";
const NOT_DELETED: &str = "The picture could not be deleted. Try again in a moment.";

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub pictures: usize,
    pub bytes: u64,
    /// For the loader to look through one picture.
    pub check: Duration,
    /// For another picture that is being checked, or for the library to be read after the start.
    pub patience: Duration,
}

impl Limits {
    const SERVICE: Self =
        Self { pictures: 256, bytes: 1024 * 1024 * 1024, check: Duration::from_secs(30), patience: Duration::from_secs(20) };
}

/// The user's pictures, each in a file with a random name. What the user called it is only kept inside.
pub struct FileMedia {
    shared: Arc<Shared>,
}

struct Shared {
    folder: crate::FolderSource,
    loader: Arc<dyn MediaLoader>,
    log: Arc<dyn Log>,
    limits: Limits,
    /// Never held while a file or a picture is being read.
    library: Mutex<Library>,
    changed: Condvar,
}

#[derive(Default)]
struct Library {
    phase: Phase,
    entries: Vec<Entry>,
    next: u64,
    /// Places promised to pictures that are still being checked or written.
    promised: (usize, u64),
    checking: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Loading,
    Ready,
    Broken,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    /// Counts up, so that the pictures stay in the order in which they were added.
    number: u64,
    item: MediaItem,
}

/// Whether the library may have made a file with this name.
pub fn is_file(name: &str) -> bool {
    [READY, UNFINISHED].iter().any(|kind| name.strip_suffix(kind).is_some_and(is_media_id))
}

/// It never becomes a path, but the app shows it and may offer it for saving.
fn is_name(name: &str) -> bool {
    let forbidden = |c: char| c.is_control() || matches!(c, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '\\' | '/');
    !name.trim().is_empty() && name.chars().count() <= 150 && !name.contains(forbidden) && !matches!(name, "." | "..")
}

impl FileMedia {
    /// Returns at once and reads the library on a thread of its own. Without a folder there is no library.
    pub fn open(folder: impl Into<crate::FolderSource>, loader: Arc<dyn MediaLoader>, log: Arc<dyn Log>) -> Self {
        Self::with(folder, loader, log, Limits::SERVICE)
    }

    pub(crate) fn with(folder: impl Into<crate::FolderSource>, loader: Arc<dyn MediaLoader>, log: Arc<dyn Log>, limits: Limits) -> Self {
        let shared = Arc::new(Shared { folder: folder.into(), loader, log, limits, library: Mutex::default(), changed: Condvar::new() });
        let loading = shared.clone();
        if thread::Builder::new()
            .name("noCUE library".into())
            .spawn(move || {
                if loading.folder.pending() {
                    lock(&loading.library).phase = Phase::Broken;
                    loading.changed.notify_all();
                    while loading.folder.pending() {
                        if Arc::strong_count(&loading) == 1 {
                            return;
                        }
                        thread::sleep(Duration::from_millis(200));
                    }
                }
                loading.load();
            })
            .is_err()
        {
            shared.load();
        }
        Self { shared }
    }
}

impl MediaLibrary for FileMedia {
    fn list(&self) -> Result<Vec<MediaItem>, String> {
        Ok(self.shared.ready()?.0.entries.iter().map(|entry| entry.item.clone()).collect())
    }

    fn add(&self, name: &str, content: Vec<u8>, stop: &Stop) -> Result<MediaItem, String> {
        let shared = &self.shared;
        if !is_name(name) {
            return Err(BAD_NAME.into());
        }
        if !(1..=MAX_MEDIA_BYTES).contains(&content.len()) {
            return Err(BAD_SIZE.into());
        }
        let bytes = content.len() as u64;
        let place = Place::take(shared, bytes)?;
        let content = Arc::new(content);
        let info = shared.check(&content, stop)?;
        if stop.is_requested() {
            return Err(STOPPED.into());
        }
        let save = || {
            let id = win::random_id()?;
            let item = MediaItem { id, name: name.into(), width: info.width, height: info.height, frame_count: info.frame_count, bytes };
            let entry = Entry { number: place.number, item };
            shared.write(&entry, &content)?;
            Ok(entry)
        };
        let entry = save().map_err(|error: io::Error| {
            shared.log.problem(&format!("A picture could not be saved: {error}"));
            NOT_SAVED
        })?;
        Ok(place.fill(entry))
    }

    fn get(&self, id: &str) -> Result<Vec<u8>, String> {
        // From here on the id is ours, not the caller's.
        let (entry, folder) = self.shared.find(id)?;
        let read = || {
            let (mut file, found) = open_entry(&folder.file(&(entry.item.id.clone() + READY)), files::MOMENT)?;
            if found.item != entry.item {
                return Err(io::ErrorKind::InvalidData.into());
            }
            files::read_exact(&mut file, entry.item.bytes as usize)
        };
        read().map_err(|error: io::Error| match error.kind() {
            io::ErrorKind::NotFound => GONE.into(),
            _ => {
                self.shared.log.problem(&format!("A picture could not be read: {error}"));
                NOT_READ.into()
            }
        })
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let (mut library, folder) = self.shared.ready()?;
        let at = library.entries.iter().position(|entry| entry.item.id == id).ok_or(GONE)?;
        // Taken out in one step, so that of two callers only one gets it. Nobody else gets its place before it is really gone.
        let entry = library.entries.remove(at);
        let place = Place::promise(&self.shared, &mut library, entry.number, entry.item.bytes);
        drop(library);
        files::remove(&folder.file(&(entry.item.id.clone() + READY))).map_err(|error| {
            self.shared.log.problem(&format!("A picture could not be deleted: {error}"));
            // It would be back after the next start, so do not hide it.
            place.fill(entry);
            NOT_DELETED.into()
        })
    }
}

impl Library {
    fn insert(&mut self, entry: Entry) {
        let at = self.entries.partition_point(|other| other.number < entry.number);
        self.entries.insert(at, entry);
    }
}

/// A place in the library for a picture that is on its way, or on its way out. Free again when this is dropped.
struct Place<'a> {
    shared: &'a Shared,
    number: u64,
    bytes: u64,
}

impl<'a> Place<'a> {
    fn take(shared: &'a Shared, bytes: u64) -> Result<Self, String> {
        let (mut library, _) = shared.ready()?;
        let (count, promised) = library.promised;
        let used: u64 = library.entries.iter().map(|entry| entry.item.bytes).sum();
        let limits = &shared.limits;
        if library.entries.len() + count >= limits.pictures || used.saturating_add(promised).saturating_add(bytes) > limits.bytes {
            return Err(FULL.into());
        }
        let number = library.next;
        library.next = number.saturating_add(1);
        Ok(Self::promise(shared, &mut library, number, bytes))
    }

    fn promise(shared: &'a Shared, library: &mut Library, number: u64, bytes: u64) -> Self {
        let (count, promised) = library.promised;
        library.promised = (count.saturating_add(1), promised.saturating_add(bytes));
        Self { shared, number, bytes }
    }

    /// In one step, so that the picture is never counted twice or not at all.
    fn fill(self, entry: Entry) -> MediaItem {
        let item = entry.item.clone();
        let mut library = lock(&self.shared.library);
        library.insert(entry);
        self.free(&mut library);
        drop(library);
        std::mem::forget(self);
        item
    }

    fn free(&self, library: &mut Library) {
        let (count, bytes) = library.promised;
        library.promised = (count.saturating_sub(1), bytes.saturating_sub(self.bytes));
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.free(&mut lock(&self.shared.library));
    }
}

/// The right to have a picture checked. Belongs to the thread that does it, because that may go on when nobody waits for it any more.
struct Turn(Arc<Shared>);

impl Drop for Turn {
    fn drop(&mut self) {
        lock(&self.0.library).checking = false;
        self.0.changed.notify_all();
    }
}

impl Shared {
    fn load(&self) {
        let found = self.folder.get().map(|folder| self.read_folder(folder));
        let mut library = lock(&self.library);
        match found {
            Some(Ok(entries)) => {
                library.next = entries.last().map_or(0, |last| last.number.saturating_add(1));
                library.entries = entries;
                library.phase = Phase::Ready;
            }
            Some(Err(error)) => {
                self.log.problem(&format!("The picture library cannot be read: {error}"));
                library.phase = Phase::Broken;
            }
            None => library.phase = Phase::Broken,
        }
        drop(library);
        self.changed.notify_all();
    }

    fn read_folder(&self, folder: &DataFolder) -> io::Result<Vec<Entry>> {
        let mut files = Vec::new();
        for file in fs::read_dir(folder.path())? {
            let file = file?;
            let name = file.file_name();
            let Some(name) = name.to_str().filter(|name| is_file(name)) else { continue };
            match name.strip_suffix(READY) {
                Some(id) => files.push((id.to_owned(), file.path())),
                None => _ = files::remove(&file.path()),
            }
        }
        let (start, mut entries) = (Instant::now(), Vec::new());
        while !files.is_empty() {
            files.retain(|(id, path)| {
                match open_entry(path, Duration::ZERO) {
                    Ok((_, entry)) if entry.item.id == *id => entries.push(entry),
                    // Later, and not one after the other: all of them may be in use by the same program.
                    Err(error) if files::is_busy(&error) && start.elapsed() < READ_TIME => return true,
                    // It stays where it is: perhaps the disk or a newer noCUE can read it another time.
                    _ => self.log.problem("A picture in the library cannot be read and was left out."),
                }
                false
            });
            if !files.is_empty() {
                thread::sleep(Duration::from_millis(50));
            }
        }
        entries.sort_by_key(|entry| entry.number);
        Ok(entries)
    }

    /// The library once it has been read, and its folder.
    fn ready(&self) -> Result<(MutexGuard<'_, Library>, &Arc<DataFolder>), String> {
        let library = lock(&self.library);
        let wait = self.changed.wait_timeout_while(library, self.limits.patience, |library| library.phase == Phase::Loading);
        let library = wait.unwrap_or_else(PoisonError::into_inner).0;
        match (library.phase, self.folder.get()) {
            (Phase::Ready, Some(folder)) => Ok((library, folder)),
            (Phase::Loading, _) => Err(LOADING.into()),
            _ => Err(UNAVAILABLE.into()),
        }
    }

    fn find(&self, id: &str) -> Result<(Entry, &Arc<DataFolder>), String> {
        let (library, folder) = self.ready()?;
        Ok((library.entries.iter().find(|entry| entry.item.id == id).ok_or(GONE)?.clone(), folder))
    }

    /// Has the loader look through a picture, but does not depend on it: it may be slow, crash, or never come back.
    fn check(self: &Arc<Self>, content: &Arc<Vec<u8>>, stop: &Stop) -> Result<MediaInfo, String> {
        let turn = self.turn(stop)?;
        let (enough, (tell, answer)) = (Stop::new(), mpsc::sync_channel(1));
        let work = {
            let (shared, content, enough) = (self.clone(), content.clone(), enough.clone());
            move || {
                let result = catch_unwind(AssertUnwindSafe(|| shared.loader.inspect(&content, &enough)));
                drop(content);
                drop(turn);
                let _ = tell.send(result.unwrap_or_else(|_| {
                    shared.log.problem("The picture decoder failed with an internal error.");
                    Err(UNREADABLE.into())
                }));
            }
        };
        thread::Builder::new().name("noCUE picture".into()).spawn(work).map_err(|_| BUSY)?;
        let start = Instant::now();
        loop {
            match answer.recv_timeout(Duration::from_millis(50)) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Disconnected) => return Err(UNREADABLE.into()),
                Err(RecvTimeoutError::Timeout) if stop.is_requested() || start.elapsed() >= self.limits.check => {
                    enough.request();
                    return Err(if stop.is_requested() { STOPPED } else { TOO_LONG }.into());
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// One picture at a time: a film can take all the memory and a processor for a while.
    fn turn(self: &Arc<Self>, stop: &Stop) -> Result<Turn, String> {
        let start = Instant::now();
        let mut library = lock(&self.library);
        while library.checking {
            if stop.is_requested() {
                return Err(STOPPED.into());
            }
            if start.elapsed() >= self.limits.patience {
                return Err(BUSY.into());
            }
            library = self.changed.wait_timeout(library, Duration::from_millis(50)).unwrap_or_else(PoisonError::into_inner).0;
        }
        library.checking = true;
        Ok(Turn(self.clone()))
    }

    fn write(&self, entry: &Entry, content: &[u8]) -> io::Result<()> {
        let folder = self.folder.get().ok_or(io::ErrorKind::NotFound)?;
        let [unfinished, ready] = [UNFINISHED, READY].map(|kind| folder.file(&(entry.item.id.clone() + kind)));
        let json = serde_json::to_vec(entry)?;
        let length = u32::try_from(json.len()).map_err(io::Error::other)?.to_le_bytes();
        let done = files::write(&unfinished, &[&MARK, &length, &json, content]).and_then(|()| files::rename(&unfinished, &ready));
        if done.is_err() {
            let _ = files::remove(&unfinished);
        }
        done
    }
}

/// A picture's file, read up to where the picture begins. An error unless everything about it is right.
fn open_entry(path: &Path, time: Duration) -> io::Result<(fs::File, Entry)> {
    let damaged = || io::Error::from(io::ErrorKind::InvalidData);
    let (mut file, size) = files::open(path, time)?;
    let (mut mark, mut length) = ([0; 8], [0; 4]);
    file.read_exact(&mut mark)?;
    file.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if mark != MARK || length > MAX_ENTRY {
        return Err(damaged());
    }
    let entry: Entry = serde_json::from_slice(&files::read_exact(&mut file, length)?)?;
    let start = file.stream_position()?;
    let whole = size.checked_sub(start) == Some(entry.item.bytes) && entry.item.bytes <= MAX_MEDIA_BYTES as u64;
    if whole && is_media_id(&entry.item.id) && is_name(&entry.item.name) { Ok((file, entry)) } else { Err(damaged()) }
}
