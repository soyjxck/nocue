// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::{HashMap, VecDeque},
    fmt::Write as _,
    fs::File,
    io::{self, Write as _},
    mem,
    path::Path,
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use nocue_core::store::Log;

use crate::{DataFolder, files, lock, private};

const CURRENT: &str = "service.log";
const OLD: &str = "service.log.old";
#[cfg(windows)]
pub const FILES: [&str; 2] = [CURRENT, OLD];

/// Of each of the two files.
pub const MAX_BYTES: u64 = 256 * 1024;
const MAX_LINE: usize = 1000;
/// For a bug report.
const RECENT: usize = 60;
/// Waiting for the disk. When it does not keep up, the oldest are lost.
const WAITING: usize = 256;
const PROBLEMS: usize = 256;
const SECRETS: usize = 256;

/// The service's log. Whoever writes to it only leaves the line in memory. A thread of its own takes care of the file, and the last
/// lines can be read even if there is none.
pub struct FileLog {
    shared: Arc<Shared>,
}

struct Shared {
    lines: Mutex<Lines>,
    changed: Condvar,
    /// How long a problem that repeats is not written again.
    silence: Duration,
}

#[derive(Default)]
struct Lines {
    recent: VecDeque<Line>,
    /// `None` when there is no file, or no thread to write it.
    waiting: Option<VecDeque<Line>>,
    lost: usize,
    writing: bool,
    closing: bool,
    /// When each problem was last written and how long to suppress repeats.
    problems: HashMap<Arc<str>, (Instant, Duration)>,
    secrets: VecDeque<String>,
}

/// As it was given. It is cleaned only on its way out, with everything that is known to be private by then.
#[derive(Clone)]
struct Line {
    /// `None` for a line from an earlier run, which has its time in the text.
    time: Option<SystemTime>,
    text: Arc<str>,
}

impl Line {
    fn show(&self, secrets: &VecDeque<String>) -> String {
        let text = private::clean(&self.text, secrets);
        match self.time {
            Some(time) => format!("{} {text}", stamp(time)),
            None => text,
        }
    }
}

impl FileLog {
    /// Returns at once. Without a folder there are only the lines in memory.
    pub fn open(folder: impl Into<crate::FolderSource>) -> Self {
        Self::with(folder, Duration::from_secs(60))
    }

    pub(crate) fn with(folder: impl Into<crate::FolderSource>, silence: Duration) -> Self {
        let folder = folder.into();
        let may_open = folder.pending() || folder.get().is_some();
        let lines = Lines { waiting: may_open.then(VecDeque::new), ..Default::default() };
        let shared = Arc::new(Shared { lines: Mutex::new(lines), changed: Condvar::new(), silence });
        if may_open {
            let writer = shared.clone();
            if thread::Builder::new()
                .name("noCUE log".into())
                .spawn(move || {
                    while folder.pending() {
                        if lock(&writer.lines).closing {
                            return;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                    if let Some(folder) = folder.get() {
                        writer.write_lines(folder);
                    }
                })
                .is_err()
            {
                lock(&shared.lines).waiting = None;
            }
        }
        Self { shared }
    }

    /// One line in the log of the service, from a command that ends right after. Gives up quietly if that does not work.
    pub fn write_line(line: &str) {
        if let Ok(folder) = DataFolder::open() {
            let log = Self::open(Some(Arc::new(folder)));
            log.event(line);
            log.finish(Duration::from_secs(1));
        }
    }

    fn add(&self, text: &str, may_repeat: bool) {
        let line = Line { time: Some(SystemTime::now()), text: shorten(text).into() };
        let mut lines = lock(&self.shared.lines);
        if may_repeat && !lines.is_news(&line.text, self.shared.silence) {
            return;
        }
        push(&mut lines.recent, line.clone(), RECENT);
        if let Some(waiting) = &mut lines.waiting {
            let full = push(waiting, line, WAITING);
            lines.lost += usize::from(full);
        }
        drop(lines);
        self.shared.changed.notify_all();
    }
}

/// Cut between two words, because half a serial number would not be recognised as private.
fn shorten(text: &str) -> &str {
    if text.len() <= MAX_LINE {
        return text;
    }
    let start = text.get(..text.floor_char_boundary(MAX_LINE)).unwrap_or_default();
    start.rfind(char::is_whitespace).and_then(|at| start.get(..at)).unwrap_or_default()
}

/// Makes room by dropping the oldest. True when that was necessary.
fn push<T>(queue: &mut VecDeque<T>, new: T, most: usize) -> bool {
    let full = queue.len() >= most;
    if full {
        queue.pop_front();
    }
    queue.push_back(new);
    full
}

impl Log for FileLog {
    fn event(&self, line: &str) {
        self.add(line, false);
    }

    fn problem(&self, line: &str) {
        self.add(line, true);
    }

    /// Of a device id such as "commander-core:SERIAL" the part behind the colon is kept out on its own as well.
    fn keep_out(&self, private: &str) {
        let serial = private.rsplit_once(':').map(|(_, serial)| serial);
        let mut lines = lock(&self.shared.lines);
        for secret in [Some(private), serial].into_iter().flatten().map(str::trim) {
            // The account of the service itself tells nothing about anybody, but is part of many messages.
            let nothing = secret.is_empty() || secret.eq_ignore_ascii_case("SYSTEM");
            if !nothing && !lines.secrets.iter().any(|known| known == secret) {
                push(&mut lines.secrets, secret.into(), SECRETS);
            }
        }
    }

    fn recent(&self) -> String {
        let lines = lock(&self.shared.lines);
        let (recent, secrets) = (lines.recent.clone(), lines.secrets.clone());
        drop(lines);
        recent.iter().map(|line| line.show(&secrets)).collect::<Vec<_>>().join("\n")
    }

    fn finish(&self, time: Duration) {
        let lines = lock(&self.shared.lines);
        let busy = |lines: &mut Lines| lines.writing || lines.waiting.as_ref().is_some_and(|waiting| !waiting.is_empty());
        let _ = self.shared.changed.wait_timeout_while(lines, time, busy);
    }
}

impl Drop for FileLog {
    fn drop(&mut self) {
        lock(&self.shared.lines).closing = true;
        self.shared.changed.notify_all();
        self.finish(Duration::from_millis(150));
    }
}

impl Lines {
    /// Whether this problem has not been written for a while.
    fn is_news(&mut self, text: &Arc<str>, silence: Duration) -> bool {
        self.is_news_at(text, silence, Instant::now())
    }

    fn is_news_at(&mut self, text: &Arc<str>, silence: Duration, now: Instant) -> bool {
        let mut delay = silence;
        if let Some(&(last, previous)) = self.problems.get(text) {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < previous {
                return false;
            }
            // A long quiet period means a new incident. A continuing problem
            // still gets a reminder occasionally without hiding other events.
            if elapsed < previous.saturating_mul(3) {
                delay = previous.saturating_mul(2).min(Duration::from_secs(4 * 3600));
            }
        }
        if self.problems.len() >= PROBLEMS {
            self.problems.retain(|_, (last, wait)| now.saturating_duration_since(*last) < *wait);
        }
        if self.problems.len() >= PROBLEMS {
            self.problems.clear();
        }
        self.problems.insert(text.clone(), (now, delay));
        true
    }
}

impl Shared {
    fn write_lines(&self, folder: &DataFolder) {
        let earlier = earlier_lines(folder);
        let mut lines = lock(&self.lines);
        for line in earlier.into_iter().rev() {
            if lines.recent.len() < RECENT {
                lines.recent.push_front(line);
            }
        }
        drop(lines);
        loop {
            let nothing = |lines: &mut Lines| !lines.closing && lines.waiting.as_ref().is_some_and(VecDeque::is_empty);
            let mut lines = self.changed.wait_while(lock(&self.lines), nothing).unwrap_or_else(PoisonError::into_inner);
            let batch = lines.waiting.as_mut().map(mem::take).unwrap_or_default();
            if batch.is_empty() {
                return;
            }
            lines.writing = true;
            let (lost, secrets) = (mem::take(&mut lines.lost), lines.secrets.clone());
            drop(lines);

            let mut text = String::new();
            if lost > 0 {
                let _ = writeln!(text, "{} {lost} lines were lost, because the disk was too slow.", stamp(SystemTime::now()));
            }
            for line in batch {
                let _ = writeln!(text, "{}", line.show(&secrets));
            }
            // If this fails there is nobody to tell. The lines can still be read from memory.
            let _ = append(folder, &text);
            lock(&self.lines).writing = false;
            self.changed.notify_all();
        }
    }
}

fn earlier_lines(folder: &DataFolder) -> Vec<Line> {
    let read = |name| files::read(&folder.file(name), MAX_BYTES as usize, files::MOMENT).unwrap_or_default();
    let text = [OLD, CURRENT].map(|name| String::from_utf8_lossy(&read(name)).into_owned()).join("\n");
    let mut lines: Vec<Line> = text
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(RECENT)
        .map(|line| Line { time: None, text: shorten(line).into() })
        .collect();
    lines.reverse();
    lines
}

/// The file is open only while there is something to write, so that a command can write to it too, or delete it.
fn append(folder: &DataFolder, text: &str) -> io::Result<()> {
    let (current, old) = (folder.file(CURRENT), folder.file(OLD));
    let (mut file, mut size) = open_end(&current)?;
    for line in text.split_inclusive('\n') {
        let length = line.len() as u64;
        if size.saturating_add(length) > MAX_BYTES {
            drop(file);
            // If this fails, the line is lost and the file stays as long as it is allowed to be.
            files::rename(&current, &old)?;
            (file, size) = open_end(&current)?;
        }
        file.write_all(line.as_bytes())?;
        size = size.saturating_add(length);
    }
    Ok(())
}

fn open_end(path: &Path) -> io::Result<(File, u64)> {
    let file = files::patiently(files::MOMENT, || files::options().append(true).create(true).open(path))?;
    let about = file.metadata()?;
    if files::is_link(&about) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((file, about.len()))
}

/// In UTC, for example "2026-12-30 01:02:03.456Z".
pub fn stamp(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let (days, seconds) = (since.as_secs() / 86_400, since.as_secs() % 86_400);
    // After Howard Hinnant's civil_from_days (public domain). Years begin in March here, so the leap day comes last.
    let days = days + 719_468;
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{:03}Z", since.subsec_millis())
}

#[test]
fn a_continuous_failure_leaves_room_for_other_diagnostics() {
    let mut lines = Lines::default();
    let text: Arc<str> = "connection failed".into();
    let start = Instant::now();
    let silence = Duration::from_secs(60);
    let at = |lines: &mut Lines, minute| lines.is_news_at(&text, silence, start + silence * minute);
    let reports: Vec<_> = (0..600).filter(|minute| at(&mut lines, *minute)).collect();
    assert_eq!(reports, [0, 1, 3, 7, 15, 31, 63, 127, 255, 495]);
    assert!(at(&mut lines, 1800));
    assert!(at(&mut lines, 1801));
}
