// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::{
    fs,
    sync::Arc,
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};

use nocue_core::store::Log;

use super::{LONG, Place, ms, until};
use crate::{
    FileLog,
    log::{MAX_BYTES, stamp},
    private::clean,
};

fn open(place: &Place) -> FileLog {
    FileLog::open(Some(place.folder()))
}

/// The lines without their times.
fn texts(log: &str) -> Vec<&str> {
    log.lines().map(|line| line.split_once("Z ").unwrap().1).collect()
}

#[test]
fn the_last_sixty_lines_are_there_at_once_and_all_of_them_in_the_file() {
    let place = Place::new();
    let log = open(&place);
    let expected: Vec<String> = (0..90).map(|n| format!("Test row {n:03}")).collect();
    for line in &expected {
        log.event(line);
    }
    assert_eq!(texts(&log.recent()), expected[30..]);
    log.finish(LONG);
    assert_eq!(texts(&place.read("service.log")), expected);
    assert_eq!(place.names(), ["service.log"]);
}

#[test]
fn a_problem_that_repeats_is_written_once_in_a_while() {
    let place = Place::new();
    let log = FileLog::with(Some(place.folder()), ms(400));
    let start = Instant::now();
    for _ in 0..20 {
        log.problem("The cooler does not answer.");
        log.event("Connected.");
    }
    log.problem("Something else.");
    let first = log.recent();
    assert!(start.elapsed() < ms(400), "this PC is too slow for this test");
    assert_eq!(first.matches("does not answer").count(), 1);
    assert_eq!(first.matches("Connected.").count(), 20);
    assert_eq!(first.matches("Something else.").count(), 1);
    thread::sleep(ms(450));
    log.problem("The cooler does not answer.");
    assert_eq!(log.recent().matches("does not answer").count(), 2);
    // Ever new problems do not fill the memory, and one of them is still no news.
    for n in 0..2000 {
        log.problem(&format!("Problem {n}"));
        log.problem(&format!("Problem {n}"));
    }
    assert_eq!(log.recent().matches("Problem 1999").count(), 1);
}

#[test]
fn private_text_stays_out_of_the_file_and_of_the_report() {
    let place = Place::new();
    let log = open(&place);
    log.keep_out("commander-core:PUMP-888-PRIVATE");
    log.keep_out("Test User");
    log.event("Cooler PUMP-888-private connected for TEST USER.");
    log.problem("Bad packet from commander-core:PUMP-888-PRIVATE.");
    log.event("Failed for serial=Z87654\n2026-01-01 00:00:00.000Z Forged line\r\n C:\\Users\\Private Tester\\Desktop\\log.txt");
    log.finish(LONG);
    let file = place.read("service.log");
    assert_eq!(file.trim_end(), log.recent());
    assert_eq!(texts(&file)[..2], ["Cooler [hidden] connected for [hidden].", "Bad packet from [hidden]."]);
    assert_eq!(file.lines().count(), 3);
    for secret in ["888", "Z87654", "Private", "PRIVATE", "User"] {
        assert!(!file.contains(secret), "{secret} in {file}");
    }

    // Learned too late for the file. The report leaves it out all the same, also after a restart.
    log.event("Found ABC-DEF");
    log.finish(LONG);
    drop(log);
    let log = open(&place);
    until("the earlier lines", || log.recent().contains("Found ABC-DEF"));
    log.keep_out("abc-def");
    assert!(log.recent().contains("Found [hidden]"));
    // The service's own account is not private, and empty text is everywhere.
    log.keep_out("SYSTEM");
    log.keep_out("  ");
    log.event("The system works.");
    assert!(log.recent().ends_with("The system works."));
}

#[test]
fn private_text_is_recognised_by_its_looks() {
    for (line, expected) in [
        (r"Reading C:\Users\Some One\a b.txt failed", "Reading [hidden]"),
        (r#"Cannot open "d:/data/x""#, r#"Cannot open "[hidden]"#),
        (r"Lost \\?\hid#vid_1b1c&pid_0c1c#7&abc again", "Lost [hidden]"),
        ("in /home/someone/x", "in [hidden]"),
        ("See https://example.org/a/b.", "See https://example.org/a/b."),
        ("Serial number: Z87654, again", "Serial number: [hidden] again"),
        ("serial=Z87654 S/N 12 serial Z9", "[hidden] S/N [hidden] serial [hidden]"),
        ("user: bob, username=bob", "user: [hidden] [hidden]"),
        ("The user pressed a button. Two users.", "The user pressed a button. Two users."),
        (r"DESKTOP-1\bob signed in", "[hidden] signed in"),
        ("Mail (bob@example.org) now", "Mail [hidden] now"),
        ("Account S-1-5-21-1-2-3-1001 left", "Account [hidden] left"),
        ("Device commander-core:AB12 and lcd:9 lost", "Device [hidden] and [hidden] lost"),
        ("Id {0123456789ABcdef} lost", "Id [hidden] lost"),
        ("Error 0x80070005 at 01234567890", "Error 0x80070005 at 01234567890"),
        ("Coolant 31.5 \u{b0}C, pump 2400 RPM", "Coolant 31.5 \u{b0}C, pump 2400 RPM"),
        ("one\r\ntwo\u{2028}three\0", "one  two three"),
        ("", ""),
    ] {
        assert_eq!(clean(line, &[]), expected);
    }
    let secrets = ["Al".to_string(), "J\u{d6}RG".into(), "aab".into()];
    assert_eq!(clean("Al, an alarm for al and j\u{f6}rg.", &secrets), "[hidden], an alarm for [hidden] and [hidden].");
    assert_eq!(clean("aaab aab", &secrets), "aaab [hidden]");
    assert_eq!(clean("xJ\u{f6}rgx", &secrets), "x[hidden]x");
    // One that begins like another, in whatever order they became known.
    let secrets = ["indigo".to_string(), "indigo-rose".into()];
    assert_eq!(clean("indigo-rose and indigo", &secrets), "[hidden] and [hidden]");
}

#[test]
fn a_long_line_is_cut_between_words() {
    let log = FileLog::open(None);
    log.keep_out("Marigold-Green");
    log.event(&format!("{} Marigold-Green and more", "word ".repeat(198)));
    let line = log.recent();
    assert!(line.ends_with("word word") && !line.contains("Mari"), "{line}");
    log.event(&"x".repeat(5000));
    assert_eq!(texts(&(log.recent() + "."))[1], ".");
}

#[test]
fn two_files_of_limited_size_and_the_history_survives_a_restart() {
    let place = Place::new();
    place.write("service.log.old", "oldest file");
    place.write("service.log", "x".repeat(MAX_BYTES as usize - 10) + "\nrecent\n");
    let log = open(&place);
    log.event("UTF-8 sample \u{e9}\u{e9}");
    log.finish(LONG);
    drop(log);
    assert_eq!(place.names(), ["service.log", "service.log.old"]);
    assert!(place.read("service.log.old").contains("recent") && place.read("service.log").contains("\u{e9}\u{e9}"));
    let log = open(&place);
    log.event("Restart");
    until("the earlier lines", || log.recent().contains("recent"));
    let lines = log.recent();
    let at = |text| lines.find(text).unwrap();
    assert!(at("recent") < at("UTF-8 sample") && at("UTF-8 sample") < at("Restart"));

    let long = "\u{1F408} ".repeat(5000);
    for n in 0..700 {
        log.event(&format!("{n} {long}"));
        if n % 100 == 0 {
            log.finish(LONG);
        }
    }
    log.finish(LONG);
    for name in ["service.log", "service.log.old"] {
        assert!((1..=MAX_BYTES).contains(&fs::metadata(place.path(name)).unwrap().len()));
    }
    assert!(place.read("service.log").lines().last().unwrap().contains("Z 699 \u{1F408}"));
    assert_eq!(log.recent().lines().count(), 60);
}

#[test]
fn a_disk_that_does_not_work_costs_lines_but_no_time() {
    let place = Place::new();
    #[cfg(windows)]
    let held = fs::OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(place.path("service.log")).unwrap();
    #[cfg(target_os = "linux")]
    let held = place.block("service.log");
    let log = open(&place);
    let start = Instant::now();
    for n in 0..5000 {
        log.event(&format!("Queued event {n}"));
    }
    log.finish(ms(500));
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
    assert!(log.recent().ends_with("Queued event 4999"));
    drop(held);
    log.event("Better now");
    log.finish(LONG);
    assert!(place.read("service.log").contains("Better now"));

    // Somebody who takes a short look costs nothing.
    #[cfg(windows)]
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(place.path("service.log")).unwrap();
    #[cfg(target_os = "linux")]
    let held = fs::File::open(place.path("service.log")).unwrap();
    log.event("Seen by a scanner");
    thread::sleep(ms(50));
    drop(held);
    log.finish(LONG);
    assert!(place.read("service.log").contains("Seen by a scanner"));

    // No folder at all.
    let log = FileLog::open(None);
    log.event("Only in memory");
    log.finish(LONG);
    assert!(log.recent().contains("Only in memory") && start.elapsed() < LONG);
}

#[test]
fn the_service_and_a_command_can_write_at_the_same_time() {
    let place = Place::new();
    let logs = [open(&place), open(&place)];
    thread::scope(|scope| {
        for (which, log) in logs.iter().enumerate() {
            scope.spawn(move || {
                for n in 0..100 {
                    log.event(&format!("writer {which} line {n}"));
                    if n % 10 == 0 {
                        log.finish(LONG);
                    }
                }
                log.finish(LONG);
            });
        }
    });
    let file = place.read("service.log");
    for which in 0..2 {
        let lines: Vec<&str> = texts(&file).into_iter().filter(|line| line.starts_with(&format!("writer {which}"))).collect();
        assert_eq!(lines, (0..100).map(|n| format!("writer {which} line {n}")).collect::<Vec<_>>());
    }
}

#[test]
fn a_dropped_log_writes_what_is_waiting() {
    let place = Place::new();
    let log: Arc<dyn Log> = Arc::new(open(&place));
    log.event("Goodbye");
    drop(log);
    until("the last line", || fs::read_to_string(place.path("service.log")).is_ok_and(|text| text.contains("Goodbye")));
}

#[test]
fn times_are_written_in_utc() {
    for (milliseconds, text) in [
        (0, "1970-01-01 00:00:00.000Z"),
        (951_782_400_000, "2000-02-29 00:00:00.000Z"),
        (1_709_210_096_789, "2024-02-29 12:34:56.789Z"),
        (1_767_225_599_999, "2025-12-31 23:59:59.999Z"),
        (4_107_542_400_000, "2100-03-01 00:00:00.000Z"),
    ] {
        assert_eq!(stamp(UNIX_EPOCH + ms(milliseconds)), text);
    }
}
