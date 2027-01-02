// SPDX-License-Identifier: GPL-3.0-or-later
//! Writes readings into a table that every spreadsheet opens, for as long as the app runs.
//!
//! Excel takes a file apart by the list separator of this Windows, and reads its numbers with the decimal sign of this Windows. So the file has
//! both as this user has them: `;` and `,` in most of Europe, `,` and `.` in the English-speaking countries. The time is written in the one way
//! that means the same everywhere.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, channel, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    screen::WallClock,
    sensor::{SensorKind, Values},
    state::SystemState,
};
use serde::{Deserialize, Serialize};

use crate::{lock, native, user::Desktop};

// Linux Instant excludes suspend. Anchor BOOTTIME once so expiry and gaps
// include sleep without following changes to the user's wall clock.
#[cfg(target_os = "linux")]
fn now() -> Instant {
    use rustix::time::{ClockId, clock_gettime};
    static BASE: std::sync::OnceLock<(Instant, Duration)> = std::sync::OnceLock::new();
    let time = clock_gettime(ClockId::Boottime);
    let boot = Duration::new(time.tv_sec as u64, time.tv_nsec as u32);
    let (start, initial) = BASE.get_or_init(|| (Instant::now(), boot));
    start.checked_add(boot.saturating_sub(*initial)).unwrap_or_else(Instant::now)
}

#[cfg(windows)]
fn now() -> Instant {
    Instant::now()
}

/// What the user wants to have recorded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    pub sensors: Vec<Column>,
    /// Seconds from one line to the next.
    pub every: u32,
    /// Where the files go. It is made if it is not there yet.
    pub folder: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub sensor_id: String,
    /// As the user knows it. The unit is added to it.
    pub name: String,
    pub kind: SensorKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecordingState {
    /// `None` when nothing is to be recorded.
    pub recording: Option<Recording>,
    /// `None` until there is something to write.
    pub file: Option<PathBuf>,
    /// In this file.
    pub lines: u64,
    /// For the user. noCUE goes on by itself as soon as it can.
    pub problem: Option<String>,
}

/// Where recordings go as long as the user has chosen no other folder.
pub fn recordings_folder() -> Option<PathBuf> {
    native::documents().map(|folder| folder.join("noCUE"))
}

pub const MAX_COLUMNS: usize = 200;
/// What `Recording::every` can be.
pub const EVERY: RangeInclusive<u32> = 1..=3600;

/// Among the user's settings, so that a recording goes on after a restart.
const KEPT_IN: &str = "recording.json";
const MAX_KEPT: u64 = 256 << 10;

/// A file never gets longer than this, so that it still opens quickly: almost three days with a line every second.
const MAX_LINES: u64 = 250_000;
const MAX_BYTES: u64 = 50 << 20;
/// What is lost at most when the PC dies.
const SAVE_AFTER: Duration = Duration::from_secs(5);
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(30);
/// This long after a line was due, there is a gap in the table.
const GAP: Duration = Duration::from_secs(5);
/// The state comes once a second, but never quite on time.
const EARLY: Duration = Duration::from_millis(500);
/// For the end of a recording, when the disk doesn't answer.
const PATIENCE: Duration = Duration::from_secs(2);

/// What goes to the thread that writes.
enum Note {
    Report {
        state: Arc<SystemState>,
        clock: WallClock,
        at: Instant,
        fahrenheit: bool,
    },
    /// There will be nothing for a while.
    Pause(WallClock, Instant),
}

pub(crate) struct Recorder {
    desktop: Arc<dyn Desktop>,
    /// For `KEPT_IN`.
    folder: Option<PathBuf>,
    fahrenheit: AtomicBool,
    writer: Mutex<Option<Writer>>,
    /// A later user decision or shutdown always wins over automatic recovery.
    resuming: Mutex<bool>,
    state: Mutex<Arc<Mutex<RecordingState>>>,
}

struct Writer {
    notes: SyncSender<Note>,
    done: Receiver<()>,
}

impl Writer {
    /// Whatever it has been told is written before this returns, unless the disk hangs.
    fn finish(self) {
        drop(self.notes);
        let _ = self.done.recv_timeout(PATIENCE);
    }
}

impl Recorder {
    /// Goes on with what was being recorded when the app ended.
    pub fn start(desktop: Arc<dyn Desktop>, folder: Option<PathBuf>) -> Arc<Self> {
        let recorder = Arc::new(Self {
            desktop,
            folder,
            fahrenheit: AtomicBool::new(false),
            writer: Mutex::default(),
            state: Mutex::default(),
            resuming: Mutex::new(true),
        });
        if !recorder.resume() {
            let weak = Arc::downgrade(&recorder);
            let _ = thread::Builder::new().name("noCUE recording recovery".into()).spawn(move || {
                loop {
                    thread::sleep(TRY_AGAIN_AFTER);
                    if weak.upgrade().is_none_or(|recorder| recorder.resume()) {
                        break;
                    }
                }
            });
        }
        recorder
    }

    fn resume(&self) -> bool {
        let Some(folder) = self.folder.as_deref() else { return true };
        if !*lock(&self.resuming) {
            return true;
        }
        let result = nocue_hands::read_settings(|| read(folder));
        let mut resuming = lock(&self.resuming);
        if !*resuming {
            return true;
        }
        match result {
            Ok(Some(recording)) => self.begin(recording),
            Ok(None) => *lock(&self.state) = Arc::default(),
            Err(_) => {
                let state = lock(&self.state).clone();
                lock(&state).problem = Some("Recording settings could not be read. noCUE will try again in 30 seconds.".into());
                return false;
            }
        }
        *resuming = false;
        true
    }

    pub fn state(&self) -> RecordingState {
        let state = lock(&self.state).clone();
        lock(&state).clone()
    }

    pub fn set(&self, recording: Option<Recording>) -> Result<(), String> {
        if let Some(recording) = &recording {
            check(recording)?;
            // Said at once, and not only when the first line is due.
            fs::create_dir_all(&recording.folder).map_err(|error| problem(&error))?;
        }
        let folder = self.folder.as_deref().ok_or(NOT_KEPT)?;
        let mut resuming = lock(&self.resuming);
        keep(folder, recording.as_ref()).map_err(|_| NOT_KEPT)?;
        *resuming = false;
        self.end();
        match recording {
            Some(recording) => self.begin(recording),
            None => *lock(&self.state) = Arc::default(),
        }
        Ok(())
    }

    fn begin(&self, recording: Recording) {
        let state = Arc::new(Mutex::new(RecordingState { recording: Some(recording.clone()), ..Default::default() }));
        *lock(&self.state) = state.clone();
        // If the disk doesn't answer for a while, a few lines wait for it. After that there is a gap.
        let (notes, taken) = sync_channel(8);
        let (over, done) = channel();
        let table = Table::new(recording, self.desktop.signs(), state.clone());
        let spawned = thread::Builder::new().name("noCUE recording".into()).spawn(move || {
            table.write(taken);
            drop(over);
        });
        match spawned {
            Ok(_) => *lock(&self.writer) = Some(Writer { notes, done }),
            Err(error) => lock(&state).problem = Some(problem(&error)),
        }
    }

    fn end(&self) {
        let writer = lock(&self.writer).take();
        if let Some(writer) = writer {
            writer.finish();
        }
    }

    pub fn set_fahrenheit(&self, fahrenheit: bool) {
        self.fahrenheit.store(fahrenheit, Ordering::Relaxed);
    }

    pub fn hear(&self, state: &Arc<SystemState>) {
        self.tell(|| Note::Report {
            state: state.clone(),
            clock: self.desktop.clock(),
            at: now(),
            fahrenheit: self.fahrenheit.load(Ordering::Relaxed),
        });
    }

    /// The connection to the service is lost.
    pub fn pause(&self) {
        self.tell(|| Note::Pause(self.desktop.clock(), now()));
    }

    fn tell(&self, note: impl FnOnce() -> Note) {
        if let Some(writer) = &*lock(&self.writer) {
            let _ = writer.notes.try_send(note());
        }
    }

    pub fn close(&self) {
        let mut resuming = lock(&self.resuming);
        *resuming = false;
        self.end();
    }
}

#[cfg(windows)]
const NOT_KEPT: &str = "Windows could not save this setting. Check that there is free space on the Windows drive, then try again.";
#[cfg(target_os = "linux")]
const NOT_KEPT: &str = "This setting could not be saved. Check that there is free space for your home folder, then try again.";

fn check(recording: &Recording) -> Result<(), &'static str> {
    let is_text = |text: &str, longest: usize| !text.trim().is_empty() && text.chars().count() <= longest;
    if recording.sensors.is_empty() {
        return Err("Choose at least one reading to record.");
    }
    if recording.sensors.len() > MAX_COLUMNS {
        return Err("Choose at most 200 readings to record.");
    }
    if !recording.sensors.iter().all(|column| is_text(&column.sensor_id, 500) && is_text(&column.name, 500)) {
        return Err("One of these readings cannot be recorded. Choose them again.");
    }
    if !EVERY.contains(&recording.every) {
        return Err("Choose a time between one second and one hour.");
    }
    if !recording.folder.is_absolute() {
        return Err("Choose a folder for the recording.");
    }
    Ok(())
}

/// For the user.
fn problem(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            "There is no space left for the recording. Free some space, or choose another folder."
        }
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => "noCUE may not write to this folder. Choose another one.",
        _ => "The recording cannot be saved in this folder. Check that the drive is there, or choose another folder.",
    }
    .into()
}

/// Only an absent file means that recording was off.
fn read(folder: &Path) -> io::Result<Option<Recording>> {
    let file = match File::open(folder.join(KEPT_IN)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut json = Vec::new();
    file.take(MAX_KEPT + 1).read_to_end(&mut json)?;
    if json.len() as u64 > MAX_KEPT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let recording = serde_json::from_slice(&json)?;
    check(&recording).map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(Some(recording))
}

fn keep(folder: &Path, recording: Option<&Recording>) -> io::Result<()> {
    let path = folder.join(KEPT_IN);
    let Some(recording) = recording else {
        return fs::remove_file(path).or_else(|error| if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) });
    };
    let bytes = serde_json::to_vec_pretty(recording)?;
    if bytes.len() as u64 > MAX_KEPT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    nocue_hands::replace_private(&path, &bytes)
}

/// How numbers and columns are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Style {
    decimal: char,
    separator: char,
    fahrenheit: bool,
}

impl Style {
    fn new((decimal, separator): &(String, String), fahrenheit: bool) -> Self {
        // Anything can be typed into these fields of the control panel, also something that is part of a number or of the time.
        let sign = |text: &str| {
            let mut signs = text.chars();
            let sign = signs
                .next()
                .filter(|sign| !sign.is_alphanumeric() && !matches!(sign, '"' | '\'' | '-' | '+' | ':' | ' ' | '\n' | '\r' | '\0'));
            sign.filter(|_| signs.next().is_none())
        };
        let decimal = sign(decimal).unwrap_or('.');
        let usual = if decimal == ';' { ',' } else { ';' };
        Self { decimal, separator: sign(separator).filter(|sign| *sign != decimal).unwrap_or(usual), fahrenheit }
    }

    fn header(self, columns: &[Column]) -> String {
        let mut line = String::from("Time");
        for column in columns {
            let unit = match column.kind {
                SensorKind::Temperature if self.fahrenheit => " (°F)",
                SensorKind::Temperature => " (°C)",
                SensorKind::Load | SensorKind::Battery => " (%)",
                SensorKind::Speed => " (rpm)",
                SensorKind::Power => " (W)",
                SensorKind::Clock => " (MHz)",
                SensorKind::Voltage => " (V)",
                SensorKind::Current => " (A)",
                SensorKind::Switch => "",
            };
            let name: String = column.name.trim().chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
            line.push(self.separator);
            // A spreadsheet would take it for a formula.
            let is_formula = name.starts_with(['=', '+', '-', '@']);
            let text = format!("{}{name}{unit}", if is_formula { " " } else { "" });
            if text.contains([self.separator, '"']) {
                line.push('"');
                line.push_str(&text.replace('"', "\"\""));
                line.push('"');
            } else {
                line.push_str(&text);
            }
        }
        line.push_str("\r\n");
        line
    }

    /// `values`: none at all where the table has a gap.
    fn line(self, clock: &WallClock, columns: &[Column], values: Option<&Values>) -> String {
        let WallClock { year, month, day, hour, minute, second, .. } = clock;
        let mut line = format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}");
        for column in columns {
            line.push(self.separator);
            if let Some(value) = values.and_then(|values| values.get(&column.sensor_id)).filter(|value| value.is_finite()) {
                let number = match column.kind {
                    SensorKind::Temperature if self.fahrenheit => format!("{:.1}", value * 1.8 + 32.0),
                    SensorKind::Temperature | SensorKind::Load | SensorKind::Power => format!("{value:.1}"),
                    SensorKind::Speed | SensorKind::Clock | SensorKind::Battery | SensorKind::Switch => format!("{value:.0}"),
                    SensorKind::Voltage => format!("{value:.3}"),
                    SensorKind::Current => format!("{value:.2}"),
                };
                line.extend(number.chars().map(|c| if c == '.' { self.decimal } else { c }));
            }
        }
        line.push_str("\r\n");
        line
    }
}

/// One recording, in as many files as it takes.
struct Table {
    recording: Recording,
    signs: (String, String),
    sheet: Option<Sheet>,
    state: Arc<Mutex<RecordingState>>,
    written_at: Option<Instant>,
    /// After a failure: not before.
    try_again: Option<Instant>,
}

struct Sheet {
    file: File,
    style: Style,
    lines: u64,
    bytes: u64,
    /// The last line is one without values.
    has_gap: bool,
    /// Something in it isn't on the disk for certain.
    unsaved_since: Option<Instant>,
}

impl Table {
    fn new(recording: Recording, signs: (String, String), state: Arc<Mutex<RecordingState>>) -> Self {
        Self { recording, signs, sheet: None, state, written_at: None, try_again: None }
    }

    /// Until there will be no more notes.
    fn write(mut self, notes: Receiver<Note>) {
        loop {
            let unsaved_since = self.sheet.as_ref().and_then(|sheet| sheet.unsaved_since);
            let note = match unsaved_since.map(|since| (since + SAVE_AFTER).saturating_duration_since(now())) {
                None => notes.recv().map_err(|_| RecvTimeoutError::Disconnected),
                // Also when there is always another note.
                Some(Duration::ZERO) => Err(RecvTimeoutError::Timeout),
                Some(time) => notes.recv_timeout(time),
            };
            match note {
                Ok(note) => self.take(note),
                Err(RecvTimeoutError::Timeout) => self.save(now()),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.save(now());
    }

    fn take(&mut self, note: Note) {
        let (at, done) = match note {
            Note::Pause(clock, at) => (at, self.gap(&clock)),
            Note::Report { state, clock, at, fahrenheit } => {
                let since = self.written_at.map(|written_at| at.saturating_duration_since(written_at));
                let every = Duration::from_secs(self.recording.every.into());
                if since.is_some_and(|since| since + EARLY < every) || self.try_again.is_some_and(|then| at < then) {
                    return;
                }
                let is_late = since.is_some_and(|since| since > every + GAP);
                (at, self.report(&state.values, &clock, at, fahrenheit, is_late))
            }
        };
        self.see(done, at);
    }

    fn report(&mut self, values: &Values, clock: &WallClock, at: Instant, fahrenheit: bool, is_late: bool) -> io::Result<()> {
        let style = Style::new(&self.signs, fahrenheit);
        if self.sheet.as_ref().is_none_or(|sheet| sheet.style != style || sheet.lines >= MAX_LINES || sheet.bytes >= MAX_BYTES) {
            self.save(at);
            self.sheet = None;
            let (sheet, path) = Sheet::create(&self.recording, clock, style)?;
            self.sheet = Some(sheet);
            let mut state = lock(&self.state);
            state.file = Some(path);
            state.lines = 0;
        } else if is_late {
            self.gap(clock)?;
        }
        if let Some(sheet) = &mut self.sheet {
            sheet.append(&style.line(clock, &self.recording.sensors, Some(values)))?;
            sheet.has_gap = false;
            lock(&self.state).lines = sheet.lines;
        }
        self.written_at = Some(at);
        Ok(())
    }

    /// A line with nothing but the time, so that a chart is interrupted here as well.
    fn gap(&mut self, clock: &WallClock) -> io::Result<()> {
        if let Some(sheet) = self.sheet.as_mut().filter(|sheet| !sheet.has_gap) {
            sheet.append(&sheet.style.line(clock, &self.recording.sensors, None))?;
            sheet.has_gap = true;
            lock(&self.state).lines = sheet.lines;
        }
        Ok(())
    }

    fn save(&mut self, at: Instant) {
        let done = self.sheet.as_mut().map_or(Ok(()), Sheet::save);
        if done.is_err() {
            self.see(done, at);
        }
    }

    fn see(&mut self, done: io::Result<()>, at: Instant) {
        let problem = done.err().map(|error| problem(&error));
        if problem.is_some() {
            // Another file then: nobody knows how much of the last line is in this one.
            self.sheet = None;
            self.try_again = Some(at + TRY_AGAIN_AFTER);
        } else if self.sheet.is_none() {
            return;
        }
        lock(&self.state).problem = problem;
    }
}

impl Sheet {
    fn create(recording: &Recording, clock: &WallClock, style: Style) -> io::Result<(Self, PathBuf)> {
        fs::create_dir_all(&recording.folder)?;
        let WallClock { year, month, day, hour, minute, second, .. } = clock;
        let name = format!("noCUE {year:04}-{month:02}-{day:02} {hour:02}-{minute:02}-{second:02}");
        let names = std::iter::once(format!("{name}.csv")).chain((2..100).map(|number| format!("{name} ({number}).csv")));
        for path in names.map(|name| recording.folder.join(name)) {
            match nocue_hands::create_private(&path) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
                Ok(file) => {
                    let mut sheet = Self { file, style, lines: 0, bytes: 0, has_gap: false, unsaved_since: None };
                    // Excel needs the mark at the beginning to read "°C" as it is meant.
                    if let Err(error) = sheet.append(&format!("\u{feff}{}", style.header(&recording.sensors))) {
                        drop(sheet);
                        let _ = fs::remove_file(path);
                        return Err(error);
                    }
                    sheet.lines = 0;
                    return Ok((sheet, path));
                }
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    /// In one piece, so that a program that dies here leaves no half of a line.
    fn append(&mut self, line: &str) -> io::Result<()> {
        self.file.write_all(line.as_bytes())?;
        self.lines += 1;
        self.bytes += line.len() as u64;
        self.unsaved_since.get_or_insert_with(now);
        Ok(())
    }

    fn save(&mut self) -> io::Result<()> {
        if self.unsaved_since.take().is_some() { self.file.sync_data() } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests;
