// SPDX-License-Identifier: GPL-3.0-or-later
use crate::Program;
use nocue_core::{
    scene::{Cue, Moment},
    screen::WallClock,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Where the desktop keeps them. Every language has its own name for that folder, and the user can choose another one.
pub(crate) fn documents() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let settings = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute());
    let folders = fs::read_to_string(settings.unwrap_or_else(|| home.join(".config")).join("user-dirs.dirs"));
    Some(folders.ok().and_then(|folders| documents_in(&folders, &home)).unwrap_or_else(|| home.join("Documents")))
}

/// What `user-dirs.dirs` says: a path in quotes that begins with `$HOME` or a slash, with a backslash before some signs.
fn documents_in(folders: &str, home: &Path) -> Option<PathBuf> {
    let value = folders.lines().find_map(|line| line.trim().strip_prefix("XDG_DOCUMENTS_DIR="))?;
    let value = value.strip_prefix('"')?.strip_suffix('"')?;
    let (start, rest) = value.strip_prefix("$HOME").map_or((Path::new("/"), value), |rest| (home, rest));
    let mut signs = rest.strip_prefix('/')?.trim_start_matches('/').chars();
    let mut path = String::new();
    while let Some(sign) = signs.next() {
        path.push(if sign == '\\' { signs.next()? } else { sign });
    }
    Some(start.join(path))
}

pub(crate) fn program_windows(_: u32) -> Vec<Program> {
    vec![]
}
pub(crate) fn watch(_: Vec<Cue>, _: Box<dyn Fn(Vec<Cue>) + Send>) -> io::Result<Box<dyn Send>> {
    Err(io::ErrorKind::Unsupported.into())
}
pub(crate) fn signs() -> (String, String) {
    (".".into(), ",".into())
}
pub fn clock() -> WallClock {
    use chrono::{Datelike, Local, Timelike};
    let t = Local::now();
    WallClock {
        year: t.year() as u16,
        month: t.month() as u8,
        day: t.day() as u8,
        weekday: t.weekday().num_days_from_sunday() as u8,
        hour: t.hour() as u8,
        minute: t.minute() as u8,
        second: t.second() as u8,
        millisecond: t.timestamp_subsec_millis() as u16,
    }
}
pub(crate) fn moment() -> Moment {
    let WallClock { hour, minute, second, weekday, .. } = clock();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| u64::try_from(time.as_millis()).unwrap_or(u64::MAX));
    Moment { now, second: (u32::from(hour) * 60 + u32::from(minute)) * 60 + u32::from(second), weekday }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_are_where_the_desktop_keeps_them() {
        let home = Path::new("/home/test");
        let find = |line: &str| documents_in(&format!("# Written by the desktop\nXDG_MUSIC_DIR=\"$HOME/Musik\"\n{line}\n"), home);
        assert_eq!(find(r#"XDG_DOCUMENTS_DIR="$HOME/Dokumente""#), Some("/home/test/Dokumente".into()));
        assert_eq!(find(r#"XDG_DOCUMENTS_DIR="/data/for \$ and \"more\"""#), Some(r#"/data/for $ and "more""#.into()));
        assert_eq!(find(r#"XDG_DOCUMENTS_DIR="$HOME/""#), Some(home.into()), "there is no folder for them");
        for line in ["", "XDG_DOCUMENTS_DIR=", r#"XDG_DOCUMENTS_DIR="Dokumente""#, r#"# XDG_DOCUMENTS_DIR="$HOME/Dokumente""#] {
            assert_eq!(find(line), None, "{line}");
        }
    }
}
