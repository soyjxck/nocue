// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::tests::fake::{FakeDesktop, Folder, MORNING, until};

fn column(sensor_id: &str, name: &str, kind: SensorKind) -> Column {
    Column { sensor_id: sensor_id.into(), name: name.into(), kind }
}

fn values(all: &[(&str, f64)]) -> Values {
    all.iter().map(|&(id, value)| (id.into(), value)).collect()
}

fn european(fahrenheit: bool) -> Style {
    Style { decimal: ',', separator: ';', fahrenheit }
}

/// A recording whose clocks the test sets.
struct Desk {
    table: Table,
    start: Instant,
    state: Arc<Mutex<RecordingState>>,
    folder: Folder,
    fahrenheit: bool,
}

impl Desk {
    fn new(every: u32) -> Self {
        let folder = Folder::new();
        let sensors = vec![column("cpu", "CPU", SensorKind::Temperature), column("fan", "Fan 1", SensorKind::Speed)];
        let recording = Recording { sensors, every, folder: folder.0.join("a").join("b") };
        let state = Arc::new(Mutex::new(RecordingState::default()));
        let table = Table::new(recording, (",".into(), ";".into()), state.clone());
        Self { table, start: Instant::now(), state, folder, fahrenheit: false }
    }

    fn clock(second: u64) -> WallClock {
        let part = |number: u64| (number % 60) as u8;
        WallClock { hour: 9 + (second / 3600) as u8, minute: part(second / 60), second: part(second), ..MORNING }
    }

    /// `at`: in milliseconds.
    fn report(&mut self, at: u64, all: &[(&str, f64)]) {
        let state = Arc::new(SystemState { values: values(all), ..Default::default() });
        let (clock, at) = (Self::clock(at / 1000), self.start + Duration::from_millis(at));
        self.table.take(Note::Report { state, clock, at, fahrenheit: self.fahrenheit });
    }

    fn files(&self) -> Vec<String> {
        let folder = &self.table.recording.folder;
        let mut files: Vec<_> = fs::read_dir(folder).unwrap().map(|file| file.unwrap().path()).collect();
        files.sort();
        files.iter().map(|path| fs::read_to_string(path).unwrap()).collect()
    }

    /// Everything but the first line.
    fn lines(&self) -> Vec<String> {
        self.files().iter().flat_map(|file| file.lines().skip(1).map(str::to_owned).collect::<Vec<_>>()).collect()
    }
}

#[test]
fn numbers_and_columns_are_as_this_user_has_them_in_windows() {
    let style = |decimal: &str, separator: &str| {
        let style = Style::new(&(decimal.into(), separator.into()), false);
        (style.decimal, style.separator)
    };
    assert_eq!(style(",", ";"), (',', ';'));
    assert_eq!(style(".", ","), ('.', ','));
    assert_eq!(style("٫", "؛"), ('٫', '؛'));
    assert_eq!(style(",", ","), (',', ';'), "nobody could tell them apart");
    assert_eq!(style(";", ";"), (';', ','));
    for odd in ["", " ", "ab", "5", "-", ":", "\"", "\n"] {
        assert_eq!(style(odd, odd), ('.', ';'), "{odd:?}");
    }

    let columns = [
        column("t", "CPU", SensorKind::Temperature),
        column("l", "Load", SensorKind::Load),
        column("s", "Pump; \"left\"", SensorKind::Speed),
        column("p", "=1+1", SensorKind::Power),
        column("c", "Clock", SensorKind::Clock),
        column("v", "12 V", SensorKind::Voltage),
        column("a", "Current", SensorKind::Current),
        column("b", "Mouse\n", SensorKind::Battery),
        column("w", "Charging", SensorKind::Switch),
    ];
    let all = [("t", 41.26), ("l", 7.0), ("s", 1234.6), ("p", 65.55), ("c", 5049.9), ("v", 12.0341), ("a", 1.005), ("b", 80.0), ("w", 1.0)];
    let style = european(false);
    assert_eq!(
        style.header(&columns),
        "Time;CPU (°C);Load (%);\"Pump; \"\"left\"\" (rpm)\"; =1+1 (W);Clock (MHz);12 V (V);Current (A);Mouse (%);Charging\r\n"
    );
    assert_eq!(style.line(&MORNING, &columns, Some(&values(&all))), "2026-12-30 09:05:00;41,3;7,0;1235;65,5;5050;12,034;1,00;80;1\r\n");
    let missing = [("t", f64::NAN), ("s", f64::INFINITY), ("c", 0.0)];
    assert_eq!(style.line(&MORNING, &columns, Some(&values(&missing))), "2026-12-30 09:05:00;;;;;0;;;;\r\n", "0 only if it is 0");
    assert_eq!(style.line(&MORNING, &columns, None), "2026-12-30 09:05:00;;;;;;;;;\r\n");
    assert!(european(true).header(&columns).starts_with("Time;CPU (°F);"));
    assert!(european(true).line(&MORNING, &columns, Some(&values(&all))).starts_with("2026-12-30 09:05:00;106,3;7,0;"));
    let english = Style { decimal: '.', separator: ',', fahrenheit: false };
    assert!(english.line(&MORNING, &columns, Some(&values(&all))).starts_with("2026-12-30 09:05:00,41.3,7.0,"));
}

#[test]
fn a_line_is_there_as_soon_as_it_is_due() {
    let mut desk = Desk::new(1);
    assert!(!desk.table.recording.folder.exists(), "nothing before there is something to write");
    desk.report(0, &[("cpu", 40.0), ("fan", 800.0)]);
    desk.report(1003, &[("fan", 805.0)]);
    // Not quite a second later, and one right after that because of a new connection.
    desk.report(1960, &[("cpu", 41.0)]);
    desk.report(2100, &[("cpu", 99.0)]);
    let whole =
        "\u{feff}Time;CPU (°C);Fan 1 (rpm)\r\n2026-12-30 09:00:00;40,0;800\r\n2026-12-30 09:00:01;;805\r\n2026-12-30 09:00:01;41,0;\r\n";
    assert_eq!(desk.files(), [whole]);
    let state = lock(&desk.state).clone();
    assert_eq!((state.lines, state.problem), (3, None));
    assert_eq!(state.file.unwrap(), desk.folder.0.join("a").join("b").join("noCUE 2026-12-30 09-00-00.csv"));

    let mut desk = Desk::new(5);
    for second in 0..21 {
        desk.report(second * 1005, &[("cpu", second as f64)]);
    }
    let seconds: Vec<_> = desk.lines().iter().map(|line| line[17..].to_owned()).collect();
    assert_eq!(seconds, ["00;0,0;", "05;5,0;", "10;10,0;", "15;15,0;", "20;20,0;"]);
}

#[test]
fn where_there_was_nothing_the_table_has_a_gap() {
    let mut desk = Desk::new(1);
    desk.report(0, &[("cpu", 40.0)]);
    desk.report(1000, &[("cpu", 40.0)]);
    // The PC has slept.
    desk.report(600_000, &[("cpu", 30.0)]);
    // The service has been started again. The second word is about the same.
    desk.table.take(Note::Pause(Desk::clock(601), desk.start + Duration::from_secs(601)));
    desk.table.take(Note::Pause(Desk::clock(603), desk.start + Duration::from_secs(603)));
    desk.report(620_000, &[("cpu", 31.0)]);
    desk.report(621_000, &[]);
    let lines: Vec<_> = desk.lines().iter().map(|line| line[14..].to_owned()).collect();
    assert_eq!(lines, ["00:00;40,0;", "00:01;40,0;", "10:00;;", "10:00;30,0;", "10:01;;", "10:20;31,0;", "10:21;;"]);
    // Nothing to interrupt yet.
    let mut desk = Desk::new(1);
    desk.table.take(Note::Pause(MORNING, desk.start));
    assert!(!desk.table.recording.folder.exists());
}

#[test]
fn a_new_file_begins_when_the_unit_changes_or_the_old_one_is_long() {
    let mut desk = Desk::new(1);
    desk.report(0, &[("cpu", 40.0)]);
    desk.fahrenheit = true;
    desk.report(1000, &[("cpu", 40.0)]);
    desk.report(2000, &[("cpu", 40.0)]);
    desk.table.sheet.as_mut().unwrap().lines = MAX_LINES - 1;
    desk.report(3000, &[("cpu", 40.0)]);
    desk.report(4000, &[("cpu", 41.0)]);
    desk.table.sheet.as_mut().unwrap().bytes = MAX_BYTES;
    // The clock has been set back, so there is such a file already.
    desk.start -= Duration::from_secs(10);
    desk.table.written_at = None;
    desk.report(4000, &[("cpu", 42.0)]);
    let files = desk.files();
    let counts: Vec<_> = files.iter().map(|file| (file.contains("°F"), file.lines().count())).collect();
    assert_eq!(counts, [(false, 2), (true, 4), (true, 2), (true, 2)], "{files:?}");
    let last = lock(&desk.state).file.clone().unwrap();
    assert_eq!(last.file_name().unwrap(), "noCUE 2026-12-30 09-00-04 (2).csv");
    assert_eq!(fs::read_to_string(last).unwrap().lines().last(), Some("2026-12-30 09:00:04;107,6;"));
}

#[test]
fn a_folder_that_cannot_be_used_is_tried_again_later() {
    let mut desk = Desk::new(1);
    let folder = desk.table.recording.folder.clone();
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    fs::write(&folder, "a file of somebody else").unwrap();
    desk.report(0, &[("cpu", 40.0)]);
    let state = lock(&desk.state).clone();
    assert!(state.problem.is_some_and(|text| text.contains("folder")) && state.file.is_none());
    fs::remove_file(&folder).unwrap();
    desk.report(1000, &[("cpu", 40.0)]);
    desk.report(29_000, &[("cpu", 40.0)]);
    assert!(!folder.exists(), "not every second");
    desk.report(30_000, &[("cpu", 41.0)]);
    assert_eq!(desk.lines(), ["2026-12-30 09:00:30;41,0;"]);
    assert_eq!(lock(&desk.state).problem, None);
}

fn recording(folder: &Folder) -> Recording {
    Recording { sensors: vec![column("cpu", "CPU", SensorKind::Temperature)], every: 1, folder: folder.0.join("tables") }
}

#[test]
fn a_recording_goes_on_after_a_restart_of_the_app() {
    let folder = Folder::new();
    let start = || Recorder::start(FakeDesktop::new(), Some(folder.0.clone()));
    let report = |recorder: &Recorder, value| {
        let state = SystemState { values: values(&[("cpu", value)]), ..Default::default() };
        recorder.hear(&Arc::new(state));
    };
    let recorder = start();
    report(&recorder, 1.0);
    assert_eq!((recorder.state(), folder.names()), (RecordingState::default(), vec![]), "nothing that nobody has asked for");
    recorder.set(Some(recording(&folder))).unwrap();
    assert_eq!(recorder.state().recording, Some(recording(&folder)));
    report(&recorder, 40.0);
    until("the first line", || recorder.state().lines == 1);
    recorder.close();
    report(&recorder, 41.0);

    let recorder = start();
    assert_eq!(recorder.state().recording, Some(recording(&folder)));
    recorder.set_fahrenheit(true);
    report(&recorder, 40.0);
    until("the first line of the next file", || recorder.state().lines == 1);
    let second = recorder.state().file.unwrap();
    assert!(fs::read_to_string(second).unwrap().ends_with("09:05:00;104,0\r\n"));
    recorder.set(None).unwrap();
    report(&recorder, 42.0);
    assert_eq!((recorder.state(), folder.names()), (RecordingState::default(), vec!["tables".into()]));
    assert_eq!(fs::read_dir(folder.0.join("tables")).unwrap().count(), 2);
    assert_eq!(start().state(), RecordingState::default());
}

#[test]
#[cfg(windows)]
fn a_short_sign_in_lock_does_not_turn_off_a_recording() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = Folder::new();
    keep(&folder.0, Some(&recording(&folder))).unwrap();
    let guard = fs::OpenOptions::new().read(true).share_mode(0).open(folder.0.join(KEPT_IN)).unwrap();
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        drop(guard);
    });
    let recorder = Recorder::start(FakeDesktop::new(), Some(folder.0.clone()));
    release.join().unwrap();
    assert_eq!(recorder.state().recording, Some(recording(&folder)));
    assert!(recorder.state().problem.is_none());
    recorder.close();
}

#[test]
fn a_failed_initial_read_can_resume_and_never_overrides_a_later_choice() {
    let folder = Folder::new();
    fs::write(folder.0.join(KEPT_IN), b"bad").unwrap();
    let recorder = Recorder::start(FakeDesktop::new(), Some(folder.0.clone()));
    assert!(recorder.state().problem.is_some());
    keep(&folder.0, Some(&recording(&folder))).unwrap();
    assert!(recorder.resume());
    assert_eq!(recorder.state().recording, Some(recording(&folder)));
    recorder.close();
    fs::write(folder.0.join(KEPT_IN), b"bad").unwrap();
    let recorder = Recorder::start(FakeDesktop::new(), Some(folder.0.clone()));
    recorder.set(None).unwrap();
    keep(&folder.0, Some(&recording(&folder))).unwrap();
    assert!(recorder.resume());
    assert_eq!(recorder.state(), RecordingState::default());
}

#[cfg(target_os = "linux")]
#[test]
fn preferences_and_recordings_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new();
    let recorder = Recorder::start(FakeDesktop::new(), Some(folder.0.clone()));
    recorder.set(Some(recording(&folder))).unwrap();
    recorder.hear(&Arc::default());
    recorder.close();
    for file in [folder.0.join(KEPT_IN), recorder.state().file.unwrap()] {
        assert_eq!(fs::metadata(file).unwrap().permissions().mode() & 0o077, 0);
    }
}

#[test]
fn everything_is_written_before_a_recording_ends() {
    let folder = Folder::new();
    let recorder = Recorder::start(FakeDesktop::new(), Some(folder.0.clone()));
    for round in 1..=3 {
        recorder.set(Some(recording(&folder))).unwrap();
        recorder.hear(&Arc::new(SystemState { values: values(&[("cpu", 40.0)]), ..Default::default() }));
        recorder.pause();
        recorder.set(None).unwrap();
        let files: Vec<_> =
            fs::read_dir(folder.0.join("tables")).unwrap().map(|file| fs::read_to_string(file.unwrap().path()).unwrap()).collect();
        assert_eq!(files.len(), round);
        assert!(files.iter().all(|file| file.ends_with("09:05:00;40,0\r\n2026-12-30 09:05:00;\r\n")), "{files:?}");
    }
}

#[test]
fn odd_wishes_and_damaged_settings_are_refused() {
    let folder = Folder::new();
    let recorder = Recorder::start(FakeDesktop::new(), Some(folder.0.clone()));
    let good = recording(&folder);
    let many = vec![good.sensors[0].clone(); MAX_COLUMNS + 1];
    for bad in [
        Recording { sensors: vec![], ..good.clone() },
        Recording { sensors: many, ..good.clone() },
        Recording { sensors: vec![column("cpu", " ", SensorKind::Load)], ..good.clone() },
        Recording { every: 0, ..good.clone() },
        Recording { every: 3601, ..good.clone() },
        Recording { folder: "tables".into(), ..good.clone() },
        Recording { folder: "".into(), ..good.clone() },
    ] {
        assert!(recorder.set(Some(bad)).is_err());
    }
    fs::write(folder.0.join("file"), "").unwrap();
    assert!(recorder.set(Some(Recording { folder: folder.0.join("file"), ..good.clone() })).is_err());
    assert_eq!((recorder.state(), folder.names()), (RecordingState::default(), vec!["file".into()]));
    for damaged in [
        "",
        "{",
        "[]",
        r#"{"sensors":[],"every":1,"folder":"C:\\x"}"#,
        r#"{"sensors":[{"sensorId":"a","name":"b","kind":"load"}],"every":1,"folder":"x"}"#,
    ] {
        fs::write(folder.0.join(KEPT_IN), damaged).unwrap();
        let state = Recorder::start(FakeDesktop::new(), Some(folder.0.clone())).state();
        assert!(state.problem.is_some() && state.recording.is_none(), "{damaged}");
    }
    let nowhere = Recorder::start(FakeDesktop::new(), None);
    assert!(nowhere.set(Some(good)).is_err());
}
