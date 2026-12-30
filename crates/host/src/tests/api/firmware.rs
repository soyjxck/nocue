// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::firmware::{FirmwareControl, FirmwareState, FirmwareTarget};

fn target() -> FirmwareTarget {
    FirmwareTarget { id: "mouse:private-id".into(), version: "1.6.26".into(), pid: 0x1BAC }
}

#[derive(Default)]
struct Mouse {
    paused: AtomicBool,
    absent: AtomicBool,
    requests: AtomicUsize,
    gate: Mutex<Option<Stop>>,
    refuse: AtomicBool,
}

impl FirmwareControl for Mouse {
    fn status(&self) -> FirmwareState {
        if self.paused.load(SeqCst) {
            FirmwareState { paused: Some(target()), can_clear: self.absent.load(SeqCst), ..Default::default() }
        } else {
            FirmwareState { targets: vec![target()], ..Default::default() }
        }
    }

    fn pause(&self, expected: &FirmwareTarget) -> Result<(), String> {
        self.requests.fetch_add(1, SeqCst);
        assert_eq!(*expected, target());
        self.paused.store(true, SeqCst);
        if let Some(gate) = lock(&self.gate).clone() {
            gate.wait(ms(6000));
        }
        if self.refuse.load(SeqCst) {
            return Err("The mouse did not respond.".into());
        }
        Ok(())
    }

    fn resume(&self, expected: &FirmwareTarget) -> Result<String, String> {
        self.requests.fetch_add(1, SeqCst);
        assert_eq!(*expected, target());
        self.paused.store(false, SeqCst);
        Ok("1.7.12".into())
    }

    fn clear(&self, expected: &FirmwareTarget) -> Result<(), String> {
        assert_eq!(*expected, target());
        self.requests.fetch_add(1, SeqCst);
        self.paused.store(false, SeqCst);
        Ok(())
    }
}

fn setup(r: &Rig) -> (Api, Arc<Mouse>) {
    let mut api = api(r, &Arc::default());
    let mouse = Arc::new(Mouse::default());
    api.firmware = Some(mouse.clone());
    (api, mouse)
}

fn call(api: &Api, request: Request) -> Response {
    api.handle_from(Some(7), request, None).0
}

#[test]
fn only_current_console_and_matching_eligible_target_can_pause() {
    let mut r = Rig::new();
    let (api, mouse) = setup(&r);
    let pause = Request::PauseFirmware(target());
    assert!(matches!(call(&api, pause.clone()), Response::Error(_)));
    r.start();
    until(|| r.trace.has("target"));
    assert_eq!(api.state().firmware.targets, vec![target()]);
    for session in [None, Some(0), Some(8), Some(u32::MAX)] {
        assert!(matches!(api.handle_from(session, pause.clone(), None).0, Response::Error(_)));
    }
    for wrong in [
        FirmwareTarget { id: "mouse:other".into(), ..target() },
        FirmwareTarget { pid: 0x0C32, ..target() },
        FirmwareTarget { version: "1.6.12".into(), ..target() },
    ] {
        assert!(matches!(call(&api, Request::PauseFirmware(wrong)), Response::Error(_)));
    }
    assert!(matches!(api.handle_from(Some(7), pause.clone(), Some(vec![1])).0, Response::Error(_)));
    assert!(matches!(call(&api, Request::ResumeFirmware(target())), Response::Error(_)));
    r.clients.unknown.store(true, SeqCst);
    assert!(matches!(call(&api, pause), Response::Error(_)));
    assert_eq!(mouse.requests.load(SeqCst), 0);
    assert!(r.is_left());
}

#[test]
fn a_pause_can_only_be_cleared_for_the_missing_device_by_the_console_user() {
    let mut r = Rig::new();
    let (api, mouse) = setup(&r);
    r.start();
    mouse.paused.store(true, SeqCst);
    let clear = Request::ClearFirmwarePause(target());
    assert!(matches!(call(&api, clear.clone()), Response::Error(_)));
    mouse.absent.store(true, SeqCst);
    assert!(matches!(api.handle_from(Some(8), clear.clone(), None).0, Response::Error(_)));
    let other = FirmwareTarget { id: "mouse:other".into(), ..target() };
    assert!(matches!(call(&api, Request::ClearFirmwarePause(other)), Response::Error(_)));
    assert_eq!(mouse.requests.load(SeqCst), 0);
    assert_eq!(call(&api, clear), Response::Done);
    assert_eq!(mouse.requests.load(SeqCst), 1);
    assert!(api.state().firmware.paused.is_none());
}

#[test]
fn mouse_handoff_never_parks_cooling_or_blocks_state_and_survives_restore() {
    let mut r = Rig::new();
    let (api, mouse) = setup(&r);
    let hold = Stop::new();
    *lock(&mouse.gate) = Some(hold.clone());
    r.start();
    until(|| r.trace.has("target"));
    thread::scope(|scope| {
        let pause = scope.spawn(|| call(&api, Request::PauseFirmware(target())));
        until(|| mouse.paused.load(SeqCst));
        let reads = r.trace.count("read");
        assert_eq!(api.state().firmware.paused, Some(target()));
        assert!(matches!(call(&api, Request::ResumeFirmware(target())), Response::Error(_)));
        until(|| r.trace.count("read") > reads);
        assert!(r.is_left() && !pause.is_finished());
        hold.request();
        assert_eq!(pause.join().unwrap(), Response::Done);
    });
    assert!(matches!(call(&api, Request::Restore(NoCueConfig::default())), Response::Config(_)));
    assert_eq!(api.state().firmware.paused, Some(target()));
    assert!(matches!(call(&api, Request::PauseFirmware(target())), Response::Error(_)));
    let Response::Text(log) = call(&api, Request::Diagnostics) else { panic!() };
    assert!(!log.contains("private-id"));
    assert_eq!(call(&api, Request::ResumeFirmware(target())), Response::Text("1.7.12".into()));
    assert!(api.state().firmware.paused.is_none());
    assert_eq!(mouse.requests.load(SeqCst), 2);
    assert!(r.is_left() && !r.trace.has("onboard") && !r.trace.has("rescue"));
}

#[test]
fn failed_release_or_late_icue_keeps_recovery_without_browser_acknowledgement() {
    for competing in [false, true] {
        let mut r = Rig::new();
        let (api, mouse) = setup(&r);
        let hold = Stop::new();
        *lock(&mouse.gate) = Some(hold.clone());
        mouse.refuse.store(!competing, SeqCst);
        r.start();
        until(|| r.trace.has("target"));
        thread::scope(|scope| {
            let pause = scope.spawn(|| call(&api, Request::PauseFirmware(target())));
            until(|| mouse.paused.load(SeqCst));
            r.clients.running.store(competing, SeqCst);
            hold.request();
            assert!(matches!(pause.join().unwrap(), Response::Error(_)));
        });
        let state = api.state();
        assert!(state.firmware.targets.is_empty());
        assert_eq!(state.firmware.paused, Some(target()));
        r.clients.running.store(false, SeqCst);
        assert_eq!(call(&api, Request::ResumeFirmware(target())), Response::Text("1.7.12".into()));
    }
}
