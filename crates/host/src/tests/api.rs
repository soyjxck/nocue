// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
#[cfg(windows)]
use crate::{
    Memory,
    command::{Command, parse},
    monitor,
};
use crate::{api::Api, command::Effort, runtime};
use nocue_core::ipc::*;
#[cfg(windows)]
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub(super) const ID: &str = "7e26fdcb22ac40d096219b9b7ae799fe";

#[derive(Default)]
pub(super) struct Store {
    config: Mutex<Arc<NoCueConfig>>,
    pub reads: AtomicUsize,
    pub loading: AtomicBool,
    picture: Mutex<Option<Vec<u8>>>,
    panic: AtomicBool,
    wait: Mutex<Option<Stop>>,
    budget: Mutex<Option<Duration>>,
}
impl SettingsStore for Store {
    fn current(&self) -> Settings {
        assert!(!self.panic.load(SeqCst), "secret username");
        Settings { config: lock(&self.config).clone(), problem: None, usable: true }
    }
    fn wait_ready(&self, time: Duration) -> bool {
        *lock(&self.budget) = Some(time);
        let gate = lock(&self.wait).clone();
        if let Some(g) = gate {
            g.wait(ms(6000));
        }
        true
    }
    fn update(&self, f: &dyn Fn(&mut NoCueConfig)) -> Result<Settings, String> {
        let mut cfg = lock(&self.config);
        f(Arc::make_mut(&mut cfg));
        drop(cfg);
        Ok(self.current())
    }
    fn update_if_unchanged(&self, expected: &[u8], f: &dyn Fn(&mut NoCueConfig)) -> Result<Settings, String> {
        let mut cfg = lock(&self.config);
        if expected != nocue_engine::Rules.to_json(&cfg).as_bytes() {
            return Err(RESTORE_CONFLICT.into());
        }
        f(Arc::make_mut(&mut cfg));
        drop(cfg);
        Ok(self.current())
    }
}
impl MediaLibrary for Store {
    fn list(&self) -> Result<Vec<MediaItem>, String> {
        Ok(lock(&self.picture).as_ref().map(|v| vec![item(v.len())]).unwrap_or_default())
    }
    fn add(&self, _: &str, content: Vec<u8>, _: &Stop) -> Result<MediaItem, String> {
        let added = item(content.len());
        *lock(&self.picture) = Some(content);
        Ok(added)
    }
    fn get(&self, id: &str) -> Result<Vec<u8>, String> {
        self.reads.fetch_add(1, SeqCst);
        if id != ID || self.loading.load(SeqCst) {
            return Err("Picture unavailable.".into());
        }
        Ok(lock(&self.picture).clone().unwrap_or_else(|| vec![1]))
    }
    fn remove(&self, _: &str) -> Result<(), String> {
        *lock(&self.picture) = None;
        Ok(())
    }
}
fn item(len: usize) -> MediaItem {
    MediaItem { id: ID.into(), name: "Image".into(), width: 10, height: 10, frame_count: 1, bytes: len as u64 }
}
fn api(r: &Rig, s: &Arc<Store>) -> Api {
    Api { host: r.host.clone(), settings: s.clone(), media: s.clone(), memory: || true, firmware: None }
}

mod calibration;
mod firmware;

#[test]
fn handler_publishes_arc_identity_until_an_update_and_returns_saved_settings() {
    let mut r = Rig::new();
    let api = api(&r, &Arc::default());
    let prior = api.config();
    assert!(Arc::ptr_eq(&prior, &api.config()));
    assert!(matches!(api.handle(Request::Info, None).0, Response::Info(ServiceInfo { memory_driver_installed: true, .. })));
    assert_eq!(api.handle(Request::Config, None).0, Response::Config((*prior).clone()));
    for req in [
        Request::SetCooling(CoolingConfig { critical_coolant: 48., ..Default::default() }),
        Request::SetGeneral(GeneralConfig { fahrenheit: true }),
        Request::SetLighting(LightingConfig { brightness: 42, ..Default::default() }),
        Request::SetScreen(ScreenConfig { brightness: 43, ..Default::default() }),
    ] {
        let result = api.handle(req, None);
        assert_eq!(result.0, Response::Config((*api.config()).clone()));
    }
    let next = api.config();
    assert!(!Arc::ptr_eq(&prior, &next));
    assert_eq!(next.cooling.critical_coolant, 48.);
    assert!(next.general.fahrenheit);
    assert_eq!(next.lighting.brightness, 42);
    assert_eq!(next.screen.brightness, 43);
    r.tick();
    assert_eq!(api.state().cooling, CoolingStatus::Normal);
}

#[test]
fn a_checked_restore_tests_the_reviewed_copy_and_does_not_import_permission() {
    let r = Rig::new();
    let api = api(&r, &Arc::default());
    let expected = nocue_engine::Rules.to_json(&api.config()).into_bytes();
    let mut replacement = NoCueConfig::default();
    replacement.general.fahrenheit = true;
    replacement.devices.entry("cooler".into()).or_default().control = Some(true);
    let restore = || Request::RestoreIfUnchanged(replacement.clone());
    for wrong in [None, Some(Vec::new()), Some(vec![0; MAX_MESSAGE_BYTES + 1])] {
        assert!(matches!(api.handle(restore(), wrong).0, Response::Error(_)));
    }
    assert!(matches!(api.handle(restore(), Some(expected.clone())).0, Response::Config(_)));
    assert!(api.config().general.fahrenheit);
    assert_eq!(api.config().devices["cooler"].control, None);
    let now = api.config();
    assert_eq!(api.handle(restore(), Some(expected)).0, Response::Error(RESTORE_CONFLICT.into()));
    assert!(Arc::ptr_eq(&api.config(), &now));
}

#[test]
fn media_commands_and_deleting_the_displayed_picture() {
    let r = Rig::new();
    let api = api(&r, &Arc::default());
    let id = ID.to_owned();
    assert_eq!(api.handle(Request::AddMedia { name: "Test".into() }, Some(vec![1, 2])).0, Response::Added(item(2)));
    assert_eq!(api.handle(Request::ListMedia, None).0, Response::Media(vec![item(2)]));
    assert_eq!(api.handle(Request::GetMedia { id: id.clone() }, None), (Response::File, Some(vec![1, 2])));
    let settings = ScreenConfig { media_id: Some(id.clone()), ..Default::default() };
    assert!(matches!(api.handle(Request::SetScreen(settings), None).0, Response::Config(_)));
    assert_eq!(api.handle(Request::DiscardMedia { id: id.clone() }, None), (Response::Done, None));
    assert_eq!(api.config().screen.media_id.as_ref(), Some(&id));
    assert_eq!(api.handle(Request::ListMedia, None).0, Response::Media(vec![item(2)]));
    assert_eq!(api.handle(Request::DeleteMedia { id }, None), (Response::Done, None));
    assert_eq!(api.config().screen.media_id, None);
    assert_eq!(api.handle(Request::ListMedia, None).0, Response::Media(vec![]));
}
#[test]
fn media_paths_never_reach_store_and_extra_bytes_are_rejected() {
    let r = Rig::new();
    let store = Arc::new(Store::default());
    let api = api(&r, &store);
    for s in ["", r"..\app.exe", "../../etc", "..", r"C:\test.jpg", "abcdefgh000000000000000000000000", "0000000000000000000000000000000."]
    {
        for req in [
            Request::GetMedia { id: s.into() },
            Request::DeleteMedia { id: s.into() },
            Request::DiscardMedia { id: s.into() },
            Request::SetScreen(ScreenConfig { media_id: Some(s.into()), ..Default::default() }),
        ] {
            assert!(matches!(api.handle(req, None).0, Response::Error(_)));
        }
    }
    assert_eq!(store.reads.load(SeqCst), 0);
    assert!(matches!(api.handle(Request::AddMedia { name: "fake".into() }, None).0, Response::Error(_)));
    assert!(matches!(api.handle(Request::Config, Some(vec![1])).0, Response::Error(_)));
}
#[test]
fn request_panic_returns_no_internal_details_and_config_has_a_fallback() {
    let r = Rig::new();
    let store = Arc::<Store>::default();
    let api = api(&r, &store);
    store.panic.store(true, SeqCst);
    let (reply, _) = api.handle(Request::SetGeneral(GeneralConfig::default()), None);
    assert!(matches!(reply,Response::Error(reason) if !reason.contains("secret")));
    // What the loops were shown last.
    assert!(Arc::ptr_eq(&api.config(), &lock(&r.hub.settings).config));
}
#[test]
fn close_request_is_only_effective_while_blocked_and_waits_for_rescue() {
    let r = Rig::new();
    r.guard();
    let api = api(&r, &Arc::default());
    assert!(matches!(api.handle(Request::CloseIcue, None).0, Response::Error(_)));
    assert!(r.clients.trace.all().is_empty());
    r.clients.running.store(true, SeqCst);
    r.host.poll();
    assert_eq!(kept(&r.host, || api.handle(Request::CloseIcue, None).0), Response::Done);
    assert!(!r.is_left() && r.host.active().is_none());
}
#[test]
fn diagnostics_contains_recent_events_and_no_device_id() {
    let mut r = Rig::new();
    r.tick();
    let api = api(&r, &Arc::default());
    let (reply, _) = api.handle(Request::Diagnostics, None);
    let Response::Text(report) = reply else { panic!("missing report") };
    assert!(report.contains("Cooling Normal") && report.contains("Recent service log") && report.contains("Fake connected."));
    assert!(!report.contains("board-secret"));
}
#[test]
fn dashboard_changes_only_the_requested_setting() {
    use nocue_core::config::EffectKind;
    let r = Rig::new();
    let api = api(&r, &Arc::default());
    let adjust = |change| api.handle(Request::Adjust(change), None).0;
    let before = api.config();
    assert!(matches!(adjust(Adjustment::Profile("removed".into())), Response::Error(_)));
    assert!(matches!(adjust(Adjustment::Brightness(101)), Response::Error(_)));
    assert_eq!(api.config(), before);
    let mut expected = (*before).clone();
    expected.cooling.active_profile_id = "max".into();
    expected.lighting.brightness = 10;
    expected.lighting.effect = nocue_core::config::EffectSettings::usual(EffectKind::Spiral);
    for change in [Adjustment::Profile("max".into()), Adjustment::Brightness(10), Adjustment::Effect(EffectKind::Spiral)] {
        assert!(matches!(adjust(change), Response::Config(_)));
    }
    assert_eq!(*api.config(), expected);
}
#[test]
fn streamed_colours_are_bounded_dimmed_and_temporary() {
    use nocue_core::{color::Rgb, config::LightingConfig};
    let mut r = Rig::new();
    r.tick();
    let api = api(&r, &Arc::default());
    let submit = |count| {
        api.handle(
            Request::StreamZone { device_id: "board-secret".into(), zone: "ring".into(), pixels: vec![Rgb::new(100, 0, 0); count] },
            None,
        )
        .0
    };
    assert!(matches!(submit(2), Response::Error(_)));
    let lamp = r.hub.connected(DeviceKind::Lights, r.board.identity(), r.board.zones());
    lock(&r.hub.lamps).insert(lamp.id.clone(), lamp);
    assert!(matches!(submit(1), Response::Error(_)));
    assert_eq!(submit(2), Response::Done);
    let frame = |elapsed, enabled| {
        let mut out = [Rgb::BLACK; 2];
        let config = LightingConfig { enabled, brightness: 50, ..Default::default() };
        lock(&r.hub.stream).apply("board-secret", r.board.zones(), &config, r.hub.clock.now() + crate::ms(elapsed), &mut out);
        out
    };
    assert_eq!(frame(2999, true), [Rgb::new(50, 0, 0); 2]);
    assert_eq!(frame(0, false), [Rgb::BLACK; 2]);
    assert_eq!(frame(3000, true), [Rgb::BLACK; 2]);
}
#[test]
fn identify_accepts_only_a_current_zone() {
    let mut r = Rig::new();
    r.tick();
    let api = api(&r, &Arc::default());
    let req = Request::Identify { zone: "board-secret/ring".into() };
    assert!(matches!(api.handle(req.clone(), None).0, Response::Error(_)));
    let lamp = r.hub.connected(DeviceKind::Lights, r.board.identity(), r.board.zones());
    lock(&r.hub.lamps).insert(lamp.id.clone(), lamp);
    assert_eq!(api.handle(req, None).0, Response::Done);
    assert!(lock(&r.hub.flash).is_some());
    assert_eq!(api.state().devices.len(), 1);
}
#[test]
#[cfg(windows)]
fn console_only_data_directory_and_force_exit_warning() {
    let args = |v: &[&str]| parse(&v.iter().map(OsString::from).collect::<Vec<_>>());
    assert_eq!(args(&[]), Some(Command::Service));
    assert_eq!(args(&["--console"]), Some(Command::Console(None)));
    assert_eq!(args(&["--console", "--data", "X folder"]), Some(Command::Console(Some(PathBuf::from("X folder")))));
    assert_eq!(args(&["stop", "--anyway"]), Some(Command::Stop { anyway: true }));
    assert_eq!(args(&["stop"]), Some(Command::Stop { anyway: false }));
    assert_eq!(args(&["uninstall", "--anyway"]), Some(Command::Uninstall { anyway: true }));
    for a in ["service", "install", "uninstall", "start", "stop", "purge", "release", "rescue"] {
        assert!(args(&[a]).is_some());
        assert_eq!(args(&[a, "--data", "x"]), None);
    }
    for v in [vec!["--data", "x"], vec!["--console", "--data", ""], vec!["stop", "--console"], vec!["release", "--anyway"], vec!["bad"]] {
        assert_eq!(args(&v), None);
    }
    assert!(runtime::CONSOLE_WARNING.contains("frozen") && runtime::CONSOLE_WARNING.contains("Ctrl+C"));
}

#[test]
#[cfg(windows)]
fn local_commands_do_not_construct_parts_unnecessarily_and_log_real_errors() {
    static FAILURES: AtomicUsize = AtomicUsize::new(0);
    let factory = crate::Factory {
        parts: |_| panic!("unneeded parts"),
        lock: |_| Err("fake denial".into()),
        coolers: || panic!("nobody needs a cooler for that"),
        memory: Memory { read: || panic!("nobody asks for that"), write: |_| panic!("nobody has an answer") },
        purge: || Err("fake denial".into()),
        log_error: |e| {
            if e == "fake denial" {
                FAILURES.fetch_add(1, SeqCst);
            }
        },
    };
    // The fake lock always refuses, so nothing gets to the service manager: noCUE may be installed on this PC.
    let mut error = vec![];
    assert_eq!(crate::command::command([OsString::from("install")], factory, &mut error), 1);
    assert_eq!(error, b"fake denial\n");
    assert_eq!(FAILURES.load(SeqCst), 1);

    let purge = |is_running| crate::command::purge(factory, || is_running);
    assert_eq!(purge(Ok(false)), Err("fake denial".into()));
    assert!(purge(Ok(true)).unwrap_err().contains("Stop it first"));
    assert_eq!(purge(Err("Nobody knows.".into())), Err("Nobody knows.".into()));
}

#[test]
#[cfg(windows)]
fn official_install_location_is_required_for_termination_or_skipping_release() {
    let root = Path::new(r"C:\Program Files");
    for path in [r"C:\Program Files\Corsair\iCUE.exe", r"c:\PROGRAM FILES\CORSAIR\iCUE 5\iCUE.exe", r"C:\Program Files\Corsair\Service.exe"]
    {
        assert!(monitor::under_corsair(Path::new(path), root));
    }
    for path in [
        r"iCUE.exe",
        r"C:\Program Files\CorsairX\iCUE.exe",
        r"C:\Program Files\Corsair\..\iCUE.exe",
        r"C:\Program Files\Corsair\x:foo.exe",
        r"C:\Program Files\Corsair\x.dll",
        r"C:\Temp\ICUE.EXE",
        r"D:\Program Files\Corsair\iCUE.exe",
    ] {
        assert!(!monitor::under_corsair(Path::new(path), root));
    }
    assert!(monitor::is_client(Path::new(r"C:\Temp\ICUE.EXE")));
    assert!(!monitor::is_client(Path::new(r"C:\Program Files\Corsair\Other.exe")));
}
#[test]
#[cfg(windows)]
fn pid_scan_drops_absent_ids_and_refreshes_after_thirty_seconds() {
    let mut cache = monitor::Cache::default();
    let mut queried = vec![];
    let mut scan = |now, ids: &[u32], hit: u32, expected: &[u32]| {
        let found = cache.scan(ms(now), ids, |id| {
            queried.push(id);
            Some(id == hit)
        });
        assert_eq!(queried, expected);
        queried.clear();
        found
    };
    assert!(scan(0, &[0, 11, 22], 22, &[11, 22]));
    assert!(scan(1000, &[22, 11, 33], 22, &[33]));
    assert!(!scan(1000, &[11, 33], 22, &[]));
    assert!(scan(1000, &[11, 22, 33], 22, &[22]));
    assert!(scan(29999, &[11, 22, 33], 0, &[]));
    assert!(!scan(30000, &[11, 22, 33], 0, &[11, 22, 33]));
}

/// It could be iCUE. Until somebody knows, everything goes on, and everybody keeps asking.
#[test]
#[cfg(windows)]
fn a_process_that_did_not_say_its_name_is_asked_again() {
    let mut cache = monitor::Cache::default();
    for second in 0..5 {
        assert!(!cache.scan(ms(second * 1000), &[7, 8], |id| (id == 8).then_some(false)));
    }
    assert!(cache.scan(ms(5000), &[7, 8], |id| {
        assert_eq!(id, 7);
        Some(true)
    }));
    assert!(cache.scan(ms(6000), &[7, 8], |_| panic!("both are known")));
}

#[test]
fn initial_settings_are_published_before_cooling() {
    let mut r = Rig::new();
    lock(&r.hub.settings).usable = false;
    let store = Arc::<Store>::default();
    runtime::settings(r.host.clone(), store.clone());
    assert_eq!(*lock(&store.budget), Some(ms(1500)));
    r.tick();
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
}
#[test]
fn stalled_settings_have_a_bounded_wait_and_cannot_block_cooling() {
    let mut r = Rig::new();
    lock(&r.hub.settings).usable = false;
    let store = Arc::<Store>::default();
    let gate = Stop::new();
    *lock(&store.wait) = Some(gate.clone());
    let start = Instant::now();
    runtime::settings(r.host.clone(), store);
    let elapsed = start.elapsed();
    assert!(elapsed >= ms(1400) && elapsed < ms(3500));
    r.passes(4);
    assert_eq!(r.trace.count("read"), 4);
    r.full();
    gate.request();
    until(|| lock(&r.hub.settings).usable);
    r.tick();
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
}
const SOON: Effort = Effort { time: ms(900), none: Some(ms(300)), stuck: ms(150) };

fn free(rescue: Arc<dyn CoolerRescue>) -> bool {
    crate::command::free(&rescue, || Which::All, SOON)
}
#[test]
fn a_cooler_that_nobody_controls_is_freed() {
    let r = Rig::new();
    r.board.software.store(true, SeqCst);
    assert!(free(r.rescue.clone()));
    assert!(!r.is_left());
}
/// It could be resetting itself at that very moment.
#[test]
fn freeing_goes_on_until_the_cooler_answers() {
    let r = Rig::new();
    r.board.software.store(true, SeqCst);
    r.rescue.fails.store(true, SeqCst);
    let rescue = r.rescue.clone();
    let later = thread::spawn(move || {
        thread::sleep(ms(300));
        rescue.fails.store(false, SeqCst);
    });
    assert!(free(r.rescue.clone()));
    assert!(!r.is_left() && r.trace.count("rescue") >= 2);
    assert!(later.join().is_ok());
    for flag in [&r.rescue.fails, &r.rescue.panics] {
        flag.store(true, SeqCst);
        let start = Instant::now();
        assert!(!free(r.rescue.clone()));
        assert!(start.elapsed() >= SOON.time && start.elapsed() < SOON.time + SECOND);
        flag.store(false, SeqCst);
    }
}
#[test]
fn whoever_gets_stuck_in_windows_does_not_keep_the_next_one_from_trying() {
    struct FirstHangs(Stop, AtomicUsize);
    impl CoolerRescue for FirstHangs {
        fn hand_back(&self, _: Which, _: &Limit) -> Handback {
            if self.1.fetch_add(1, SeqCst) == 0 {
                self.0.wait(ms(5000));
            }
            Handback::Done { rescued: true }
        }
        nothing_else!();
    }
    let rescue = Arc::new(FirstHangs(Stop::new(), 0.into()));
    let start = Instant::now();
    assert!(free(rescue.clone()));
    assert!(start.elapsed() < ms(800));
    rescue.0.request();
}
#[test]
fn not_every_stuck_thread_gets_a_successor() {
    struct Stuck(Stop, AtomicUsize);
    impl CoolerRescue for Stuck {
        fn hand_back(&self, _: Which, _: &Limit) -> Handback {
            self.1.fetch_add(1, SeqCst);
            self.0.wait(ms(5000));
            Handback::Failed
        }
        nothing_else!();
    }
    let rescue = Arc::new(Stuck(Stop::new(), 0.into()));
    assert!(!free(rescue.clone()));
    assert_eq!(rescue.1.load(SeqCst), 4);
    rescue.0.request();
}
#[test]
fn a_pc_without_a_cooler_needs_nobody_to_free_one() {
    struct Late(Instant, Duration);
    impl CoolerRescue for Late {
        fn hand_back(&self, _: Which, _: &Limit) -> Handback {
            if self.0.elapsed() < self.1 { Handback::NoCooler } else { Handback::Failed }
        }
        nothing_else!();
    }
    let start = Instant::now();
    assert!(free(Arc::new(Late(start, SECOND * 9))));
    assert!(Some(start.elapsed()) >= SOON.none);
    // One that was away for a moment is not the same as none.
    assert!(!free(Arc::new(Late(Instant::now(), ms(250)))));
    // Somebody has lost one, so there is one.
    let lost: Arc<dyn CoolerRescue> = Arc::new(Late(Instant::now(), SECOND * 9));
    assert!(!crate::command::free(&lost, || Which::All, Effort { none: None, ..SOON }));
}
/// It is found out whether somebody is there before every look, and by a thread that may get stuck in that.
#[test]
fn a_process_list_that_hangs_does_not_keep_the_next_one_from_trying() {
    let r = Rig::new();
    r.board.software.store(true, SeqCst);
    let (gate, calls) = (Stop::new(), Arc::<AtomicUsize>::default());
    let (wait, count) = (gate.clone(), calls.clone());
    let which = crate::command::whoever_is_there(move || {
        if count.fetch_add(1, SeqCst) == 0 {
            wait.wait(ms(5000));
        }
        false
    });
    let rescue: Arc<dyn CoolerRescue> = r.rescue.clone();
    let start = Instant::now();
    // The first one waits for the answer. The second one does without it, and listens.
    assert!(crate::command::free(&rescue, which, Effort { time: SECOND * 4, ..SOON }));
    assert!(!r.is_left() && start.elapsed() < SECOND * 3);
    assert_eq!(calls.load(SeqCst), 1, "one stuck thread is enough");
    r.trace.tail(&["listen"]);
    gate.request();
}
#[test]
fn whoever_only_takes_a_look_at_the_cooler_does_not_control_it() {
    let somebody = Arc::<AtomicBool>::default();
    let there = somebody.clone();
    let which = crate::command::whoever_is_there(move || there.load(SeqCst));
    assert_eq!(which(), Which::All);
    somebody.store(true, SeqCst);
    let begin = Instant::now();
    let Which::Silent { since, .. } = which() else { panic!() };
    assert!(since >= begin && matches!(which(), Which::Silent { since: again, .. } if again == since));
    somebody.store(false, SeqCst);
    assert_eq!(which(), Which::All);
    somebody.store(true, SeqCst);
    assert!(matches!(which(), Which::Silent { since: again, .. } if again > since));
}

#[cfg(windows)]
mod windows_only {
    use super::*;
    /// What `stop` does with the service, without one.
    #[derive(Default)]
    struct FakeService {
        trace: Trace,
        /// It ended with an error.
        failed: AtomicBool,
        /// Windows is just starting it again after a crash.
        comes_back: AtomicBool,
        cannot_stop: AtomicBool,
        cannot_run: AtomicBool,
    }
    impl crate::scm::Stoppable for FakeService {
        fn halt(&self) -> Result<bool, String> {
            self.trace.push("halt");
            if self.cannot_stop.load(SeqCst) { Err("It does not stop.".into()) } else { Ok(!self.failed.load(SeqCst)) }
        }
        fn enable(&self, on: bool) -> Result<(), String> {
            self.trace.push(if on { "enable" } else { "disable" });
            self.cannot_stop.store(!on && self.comes_back.load(SeqCst), SeqCst);
            Ok(())
        }
        fn run(&self) -> Result<(), String> {
            self.trace.push("run");
            if self.cannot_run.load(SeqCst) { Err("It does not start.".into()) } else { Ok(()) }
        }
    }
    fn stop(service: &FakeService, anyway: bool, safe: bool) -> Result<bool, String> {
        crate::scm::stop_with(service, anyway, |must_be_there| {
            service.trace.push(if must_be_there { "ask for the lost one" } else { "ask" });
            safe
        })
    }
    #[test]
    fn a_stopped_service_is_not_enough_the_cooler_has_to_say_so() {
        let s = FakeService::default();
        assert_eq!(stop(&s, false, true), Ok(true));
        // Until the cooler has answered nothing is changed.
        assert_eq!(s.trace.all(), ["halt", "ask", "disable", "halt"]);
        // Somebody has to go on trying.
        let s = FakeService::default();
        assert_eq!(stop(&s, false, false), Ok(false));
        s.trace.tail(&["disable", "halt", "ask for the lost one", "enable", "run"]);
        let s = FakeService::default();
        assert_eq!(stop(&s, true, false), Ok(true));
        assert!(!s.trace.has("run"));
    }
    /// It has lost a cooler, or it has crashed at some time. That there is none to be seen now means nothing.
    #[test]
    fn a_service_that_failed_has_lost_a_cooler() {
        let s = FakeService::default();
        s.failed.store(true, SeqCst);
        assert_eq!(stop(&s, false, true), Ok(true));
        assert_eq!(s.trace.all(), ["halt", "disable", "halt", "ask for the lost one"]);
    }
    #[test]
    fn a_service_that_does_not_stop_keeps_its_safety_net() {
        let s = FakeService::default();
        s.cannot_stop.store(true, SeqCst);
        assert!(stop(&s, true, true).is_err());
        assert_eq!(s.trace.all(), ["halt"]);
        let s = FakeService::default();
        s.comes_back.store(true, SeqCst);
        assert_eq!(stop(&s, true, true), Err("It does not stop.".into()));
        assert_eq!(s.trace.all(), ["halt", "ask", "disable", "halt", "enable", "run"]);
        // The worst case has to be said aloud.
        let s = FakeService::default();
        s.cannot_run.store(true, SeqCst);
        assert!(stop(&s, false, false).is_err_and(|e| e.contains("It does not start.") && e.contains("Check the cooler now.")));
    }
    #[test]
    fn only_one_process_can_have_a_token() {
        let name = format!(r"Local\noCUE test {}", std::process::id());
        let first = crate::platform::Token::take(&name);
        assert!(first.is_some() && crate::platform::Token::take(&name).is_none());
        drop(first);
        assert!(crate::platform::Token::take(&name).is_some());
    }
}
#[test]
fn reject_paths_and_control_characters_in_media_labels() {
    let r = Rig::new();
    let api = api(&r, &Arc::default());
    for bad in ["", r"c:\file.png", r"folder\test.png", "../file", "a:stream", "a\nb"] {
        let req = Request::AddMedia { name: bad.into() };
        assert!(matches!(api.handle(req, Some(vec![1])).0, Response::Error(_)));
    }
    assert_eq!(api.handle(Request::ListMedia, None).0, Response::Media(vec![]));
}
#[test]
fn simultaneous_handlers_can_read_state_while_the_other_closes_icue() {
    let r = Rig::new();
    r.guard();
    r.clients.running.store(true, SeqCst);
    r.host.poll();
    let gate = Stop::new();
    *lock(&r.clients.stop_gate) = Some(gate.clone());
    let api = Arc::new(api(&r, &Arc::default()));
    let a = api.clone();
    let close = thread::spawn(move || a.handle(Request::CloseIcue, None));
    until(|| r.clients.trace.has("services"));
    assert_eq!(api.state().cooling, CoolingStatus::Blocked);
    assert!(matches!(api.handle(Request::CloseIcue, None).0, Response::Error(_)));
    assert!(matches!(api.handle(Request::Info, None).0, Response::Info(_)));
    gate.request();
    assert!(kept(&r.host, || close.join()).is_ok_and(|reply| reply.0 == Response::Done));
    assert!(!r.is_left());
}
#[test]
fn a_stalled_or_panicking_settings_publisher_cannot_take_the_cooling_thread_with_it() {
    let mut r = Rig::new();
    let store = Arc::<Store>::default();
    runtime::settings(r.host.clone(), store.clone());
    r.tick();
    store.panic.store(true, SeqCst);
    until(|| !lock(&r.hub.settings).usable);
    r.tick();
    r.full();
    store.panic.store(false, SeqCst);
    until(|| lock(&r.hub.settings).usable);
    r.tick();
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
}
#[test]
fn screen_media_id_has_to_match_the_library_format_before_saving() {
    let r = Rig::new();
    let api = api(&r, &Arc::default());
    let bad = ScreenConfig { media_id: Some(ID.to_ascii_uppercase()), ..Default::default() };
    assert!(matches!(api.handle(Request::SetScreen(bad), None).0, Response::Error(_)));
    assert!(api.config().screen.media_id.is_none());
}
