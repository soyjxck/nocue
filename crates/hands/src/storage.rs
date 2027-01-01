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

pub fn decode(bytes: &[u8]) -> Bindings {
    let Some(mut doc) = document(bytes) else { return Bindings::default() };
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
    bindings
}

pub fn read(folder: &Path) -> io::Result<Bindings> {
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
    Ok(decode(&bytes))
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
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let bytes = encode(jobs)?;
    fs::create_dir_all(folder)?;
    // The new file and its destination are in the same folder. No existing
    // file is opened for writing, even after a crash in an earlier process.
    for _ in 0..16 {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!(".keys-{}-{id}.tmp", std::process::id()));
        let mut file = match create_private(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let result = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        let result = result.and_then(|()| fs::rename(&path, folder.join("keys.json")));
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        return result;
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "Could not create a new keys file."))
}
