// SPDX-License-Identifier: GPL-3.0-or-later
use crate::Program;
use nocue_core::{
    scene::{Cue, Moment},
    screen::WallClock,
};
use std::{
    io,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
pub(crate) fn documents() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Documents"))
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
