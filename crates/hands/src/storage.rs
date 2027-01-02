// SPDX-License-Identifier: GPL-3.0-or-later
//! Keep a job on one line of its own. Skip malformed records independently,
//! including a syntax error or a bad byte on a line we wrote.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use serde_json::Value;

use crate::{Bindings, Job, Jobs, MAX_JOBS, job::valid_id};

pub const MAX_FILE_BYTES: usize = 1024 * 1024;

fn document(bytes: &[u8]) -> Option<Value> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if let Ok(doc) = serde_json::from_slice(bytes) {
        return Some(doc);
    }
    // The writer indents jobs by six spaces for usual and eight in a scene.
    // Keep the surrounding structure, including the original separators.
    let mut repaired = Vec::new();
    for line in bytes.split(|b| *b == b'\n') {
        let row = line.trim_ascii();
        if (line.starts_with(b"      \"") || line.starts_with(b"        \"")) && !row.ends_with(b"{") {
            let field = row.strip_suffix(b",").unwrap_or(row);
            let object = [b"{".as_slice(), field, b"}"].concat();
            if serde_json::from_slice::<Value>(&object).is_err() {
                repaired.extend_from_slice(b"\"\":null");
                if field.len() != row.len() {
                    repaired.push(b',');
                }
                continue;
            }
        }
        repaired.extend_from_slice(line);
        repaired.push(b'\n');
    }
    serde_json::from_slice(&repaired).ok()
}

pub fn decode(bytes: &[u8]) -> Option<Bindings> {
    let mut doc = document(bytes)?;
    // A damaged envelope is not a new, empty set of assignments.
    let fields = doc.as_object()?;
    if (!fields.is_empty() && !fields.contains_key("usual") && !fields.contains_key("scenes"))
        || ["usual", "scenes"].iter().any(|name| fields.get(*name).is_some_and(|value| !value.is_object()))
    {
        return None;
    }
    let mut count = 0;
    let mut layer = |value: Value| {
        let mut jobs = Jobs::new();
        let Value::Object(devices) = value else { return jobs };
        for (id, keys) in devices {
            let Value::Object(keys) = keys else { continue };
            if !valid_id(&id) {
                continue;
            }
            for (key, value) in keys {
                if count >= MAX_JOBS {
                    return jobs;
                }
                if valid_id(&key)
                    && let Ok(job) = serde_json::from_value::<Job>(value)
                    && job.validate().is_ok()
                {
                    jobs.entry(id.clone()).or_default().insert(key, job);
                    count += 1;
                }
            }
        }
        jobs
    };
    let mut bindings = Bindings::default();
    if let Some(usual) = doc.get_mut("usual") {
        bindings.usual = layer(usual.take());
    }
    if let Some(scenes) = doc.get_mut("scenes").and_then(Value::as_object_mut) {
        for (scene, value) in scenes {
            if valid_id(scene) {
                let jobs = layer(value.take());
                if !jobs.is_empty() {
                    bindings.scenes.insert(scene.clone(), jobs);
                }
            }
        }
    }
    Some(bindings)
}

pub fn read(folder: &Path) -> io::Result<Bindings> {
    read_settings(|| read_once(folder))
}

/// Give sign-in scanners a moment to release settings. Corrupt data is a
/// separate problem and must never be treated as a first run.
pub fn read_settings<T>(mut read: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for ms in [20, 40, 80, 160, 200] {
        match read() {
            Err(error) if busy(&error) => std::thread::sleep(std::time::Duration::from_millis(ms)),
            result => return result,
        }
    }
    read()
}

fn busy(error: &io::Error) -> bool {
    #[cfg(windows)]
    if matches!(error.raw_os_error(), Some(32 | 33)) {
        // ERROR_SHARING_VIOLATION or ERROR_LOCK_VIOLATION.
        return true;
    }
    matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
}

fn read_once(folder: &Path) -> io::Result<Bindings> {
    let file = match File::open(folder.join("keys.json")) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Bindings::default()),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The keys file is larger than 1 MiB."));
    }
    decode(&bytes).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "The key settings could not be read. Check keys.json."))
}

fn layer(bytes: &mut Vec<u8>, indent: &str, jobs: &Jobs, count: &mut usize) -> io::Result<()> {
    bytes.push(b'{');
    for (i, (device, keys)) in jobs.iter().enumerate() {
        if i > 0 {
            bytes.push(b',');
        }
        write!(bytes, "\n{indent}  {}: {{", serde_json::to_string(device)?)?;
        for (index, (key, job)) in keys.iter().enumerate() {
            if index > 0 {
                bytes.push(b',');
            }
            write!(bytes, "\n{indent}    {}: ", serde_json::to_string(key)?)?;
            serde_json::to_writer(&mut *bytes, job)?;
            *count += 1;
            if bytes.len() > MAX_FILE_BYTES || *count > MAX_JOBS {
                return Err(too_large());
            }
        }
        write!(bytes, "\n{indent}  }}")?;
    }
    write!(bytes, "\n{indent}}}")
}

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "The assignments exceed 512 jobs or 1 MiB.")
}

fn encode(jobs: &Bindings) -> io::Result<Vec<u8>> {
    let mut bytes = b"{\n  \"usual\": ".to_vec();
    let mut count = 0;
    layer(&mut bytes, "  ", &jobs.usual, &mut count)?;
    bytes.extend_from_slice(b",\n  \"scenes\": {");
    for (i, (scene, devices)) in jobs.scenes.iter().enumerate() {
        if i > 0 {
            bytes.push(b',');
        }
        write!(bytes, "\n    {}: ", serde_json::to_string(scene)?)?;
        layer(&mut bytes, "    ", devices, &mut count)?;
    }
    bytes.extend_from_slice(b"\n  }\n}\n");
    if bytes.len() > MAX_FILE_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// A new file for what is nobody else's business, such as the texts that keys type. On Windows a user's folders are closed to
/// others. On Linux they are often open to everybody who uses the PC.
pub fn create_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(target_os = "linux")]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.write(true).create_new(true).open(path)
}

pub fn write(folder: &Path, jobs: &Bindings) -> io::Result<()> {
    let bytes = encode(jobs)?;
    replace_private(&folder.join("keys.json"), &bytes)
}

/// Save a private preference file without opening an existing file for writing.
pub fn replace_private(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let folder = destination.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    // The new file and its destination are in the same folder. No existing
    // file is opened for writing, even after a crash in an earlier process.
    for _ in 0..16 {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!(".settings-{}-{id}.tmp", std::process::id()));
        let mut file = match create_private(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let result = file.write_all(bytes).and_then(|_| file.sync_all());
        drop(file);
        let result = result.and_then(|()| fs::rename(&path, destination));
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        return result;
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "Could not create a new settings file."))
}
