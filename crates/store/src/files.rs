// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::mpsc::sync_channel,
    thread,
    time::{Duration, Instant},
};

#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use windows::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
};

/// Everything may go on with the file while it is open.
#[cfg(windows)]
const SHARED: u32 = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0;

/// For opening a file in the data folder: if it is a link, then the link itself, which no function here reads.
#[cfg(windows)]
pub fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.share_mode(SHARED).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    options
}

#[cfg(windows)]
pub fn is_link(about: &Metadata) -> bool {
    about.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

/// Someone else has the file open.
#[cfg(windows)]
pub fn is_in_use(error: &io::Error) -> bool {
    [ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION].iter().any(|code| error.raw_os_error() == Some(code.0 as i32))
}

/// Whether trying again may help. A file that is being deleted denies access until the last program lets go of it.
#[cfg(windows)]
pub fn is_busy(error: &io::Error) -> bool {
    is_in_use(error) || error.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32)
}

/// Virus scanners and backups open files for this long, just after they were written. That should not fail a save.
pub const MOMENT: Duration = Duration::from_millis(200);

pub fn patiently<T>(time: Duration, action: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let (start, mut pause) = (Instant::now(), Duration::from_millis(5));
    loop {
        match action() {
            Err(error) if is_busy(&error) && start.elapsed() < time => {
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

/// For what may never come back. `None` when the time is over. The thread is left behind then, and closes whatever it still gets.
pub fn in_time<T: Send + 'static>(time: Duration, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = sync_channel(1);
    thread::Builder::new().name("noCUE folder".into()).spawn(move || _ = tx.send(work())).ok()?;
    rx.recv_timeout(time).ok()
}

/// An ordinary file, open for reading, and its size. Waits at most `time` for others who have it open.
pub fn open(path: &Path, time: Duration) -> io::Result<(File, u64)> {
    let file = patiently(time, || options().read(true).open(path))?;
    let about = file.metadata()?;
    if !about.is_file() || is_link(&about) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "This is not an ordinary file."));
    }
    Ok((file, about.len()))
}

/// Exactly `length` bytes. Memory that Windows does not have is an error here, not the end of the program.
pub fn read_exact(file: &mut File, length: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| io::ErrorKind::OutOfMemory)?;
    file.take(length as u64).read_to_end(&mut bytes)?;
    if bytes.len() == length { Ok(bytes) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
}

/// A whole file, unless it is longer than `limit`.
pub fn read(path: &Path, limit: usize, time: Duration) -> io::Result<Vec<u8>> {
    let (mut file, length) = open(path, time)?;
    match usize::try_from(length) {
        Ok(length) if length <= limit => read_exact(&mut file, length),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "The file is too long.")),
    }
}

/// Writes a file under a name of its own. It counts only once `rename` has given it the real one, so by then it must be on the disk.
pub fn write(path: &Path, parts: &[&[u8]]) -> io::Result<()> {
    let mut file = patiently(MOMENT, || options().write(true).create(true).truncate(true).open(path))?;
    for part in parts {
        file.write_all(part)?;
    }
    file.sync_all()
}

/// Takes the place of a file with the new name in one step: there is always either the old one or the new one.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    patiently(MOMENT, || fs::rename(from, to))
}

/// Fine if there is no such file.
pub fn remove(path: &Path) -> io::Result<()> {
    match patiently(MOMENT, || fs::remove_file(path)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(target_os = "linux")]
pub fn options() -> OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut o = OpenOptions::new();
    o.mode(0o600).custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32);
    o
}
#[cfg(target_os = "linux")]
pub fn is_link(m: &Metadata) -> bool {
    m.is_symlink()
}
#[cfg(target_os = "linux")]
pub fn is_busy(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::WouldBlock
}
