// SPDX-License-Identifier: GPL-3.0-or-later
use super::api::{ID, Store};
use super::*;
use crate::{
    keys::Keys,
    lighting::{Frame, Lamp, Lights},
    peripheral::{self, Screens},
    platform::Timer,
    time::{Retry, next, period},
};
use nocue_core::{
    key::*,
    option::{DeviceOption, OptionKind, OptionValue},
    screen::*,
    sensor::{SensorInfo, SensorKind, SensorSource, Values},
    state::Stranger,
};
use std::{collections::BTreeSet, sync::atomic::AtomicU32};

fn lamp() -> Lamp {
    Lamp::of_cooler("board-secret".into())
}
fn draw(lamp: &mut Lamp, r: &Rig, run: &Run) {
    lamp.tick(&Frame {
        hub: &r.hub,
        run,
        effects: &*r.engine,
        config: &LightingConfig::default(),
        sensors: &SensorSnapshot::default(),
        now: r.clock.now(),
    });
}
#[test]
fn still_frame_retries_after_150ms_then_two_seconds_then_restarts_on_a_new_generation() {
    let mut r = Rig::new();
    r.tick();
    let mut lamp = lamp();
    let run = Run::new();
    draw(&mut lamp, &r, &run);
    for (delta, count) in [(140, 1), (10, 2), (1900, 2), (100, 3)] {
        r.clock.advance(delta);
        draw(&mut lamp, &r, &run);
        assert_eq!(r.trace.count("show"), count);
    }
    r.board.software.store(false, SeqCst);
    r.tick();
    draw(&mut lamp, &r, &run);
    assert_eq!(r.trace.count("show"), 4);
    r.board.on(|op, _| if op == "read" { Err(DeviceError::lost("gone")) } else { Ok(()) });
    r.tick();
    let replacement = r.reconnect();
    r.tick();
    draw(&mut lamp, &r, &run);
    assert_eq!(lock(&replacement.frames).len(), 1);
    assert_eq!(lock(&r.board.frames).len(), 4);
}
#[test]
fn identify_flashes_only_the_matching_zone_for_three_seconds() {
    let mut r = Rig::new();
    r.tick();
    *lock(&r.hub.flash) = Some(("board-secret/ring".into(), r.clock.now()));
    let mut lamp = lamp();
    let run = Run::new();
    for (delay, color) in [(0, Rgb::WHITE), (250, Rgb::BLACK), (250, Rgb::WHITE), (2500, Rgb::BLACK)] {
        r.clock.advance(delay);
        draw(&mut lamp, &r, &run);
        assert!(lock(&r.board.frames).last().is_some_and(|f| *f == [color, color]));
    }
}
#[test]
fn only_a_lost_shared_handle_can_force_a_cooling_reconnect() {
    for lost in [false, true] {
        let mut r = Rig::new();
        r.tick();
        let mut lamp = lamp();
        let run = Run::new();
        r.board.on(move |op, _| {
            if op != "show" {
                Ok(())
            } else if lost {
                Err(DeviceError::lost("gone"))
            } else {
                Err(DeviceError::bad_reply("bad"))
            }
        });
        draw(&mut lamp, &r, &run);
        assert!(!r.trace.has("dispose"));
        r.tick();
        if lost {
            r.trace.tail(&["onboard", "rescue", "dispose"]);
            let new = r.reconnect();
            r.tick();
            draw(&mut lamp, &r, &run);
            assert_eq!(lock(&new.frames).len(), 1);
        } else {
            assert!(!r.trace.has("dispose"));
            assert_eq!(r.state().cooling, CoolingStatus::Normal);
        }
    }
}
#[test]
fn lighting_panic_never_closes_the_cooling_handle() {
    let mut r = Rig::new();
    r.tick();
    r.board.on(|op, _| {
        assert_ne!(op, "show");
        Ok(())
    });
    draw(&mut lamp(), &r, &Run::new());
    r.tick();
    assert!(!r.trace.has("dispose"));
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
}
#[test]
fn frame_schedule_keeps_phase_and_skips_stale_frames() {
    for (finished, expected) in [(103, 133), (132, 133), (133, 166), (212, 232), (1000, 1024)] {
        assert_eq!(next(ms(100), ms(33), ms(finished)), ms(expected));
    }
    assert_eq!(period(0, 30), SECOND);
    assert_eq!(period(99, 30), period(30, 30));
    assert_eq!(period(120, 60), period(60, 60));
}
#[test]
fn exponential_backoff_caps_and_resets() {
    let mut retry = Retry::default();
    let mut now = Duration::ZERO;
    for secs in [1, 2, 4, 8, 16, 30, 30] {
        assert!(retry.ready(now));
        retry.failed(now);
        now += Duration::from_secs(secs);
        assert!(!retry.ready(now - ms(1)));
    }
    retry.reset();
    retry.failed(now);
    assert!(retry.ready(now + SECOND));
}
#[test]
fn timer_and_fallback_both_wake_on_stop() {
    for event in [true, false] {
        let run = Arc::new(Run::new());
        let r = run.clone();
        let thread = thread::spawn(move || {
            let timer = Timer::new();
            let event = if event { r.event.as_ref() } else { None };
            timer.pause(ms(2), &r.stop, event);
            timer.pause(ms(5000), &r.stop, event);
        });
        thread::sleep(ms(50));
        let start = Instant::now();
        run.stop.request();
        if let Some(e) = &run.event {
            e.set();
        }
        assert!(thread.join().is_ok());
        assert!(start.elapsed() < SECOND);
    }
}

struct Display {
    board: Arc<Board>,
    frames: Trace,
    stall: Option<Stop>,
}
impl Device for Display {
    fn identity(&self) -> &DeviceIdentity {
        &self.board.id
    }
    fn close(&self) {
        self.frames.push("dispose");
    }
}
impl ScreenDevice for Display {
    fn show_status(
        &self,
        _: &nocue_core::sensor::SensorSnapshot,
        _: nocue_core::screen::WallClock,
        fahrenheit: bool,
        _: &Limit,
    ) -> DeviceResult<()> {
        self.frames.push(if fahrenheit { "status-f" } else { "status-c" });
        Ok(())
    }
    fn size(&self) -> (u32, u32) {
        (480, 480)
    }
    fn max_fps(&self) -> u32 {
        30
    }
    fn show_jpeg(&self, jpeg: &[u8], _: &Limit) -> DeviceResult<()> {
        self.frames.push(if jpeg == [1] { "picture" } else { "frame" });
        if let Some(stop) = &self.stall {
            stop.wait(ms(6000));
        }
        Ok(())
    }
    fn set_brightness(&self, _: u8, _: &Limit) -> DeviceResult<()> {
        self.frames.push("brightness");
        Ok(())
    }
    fn release(&self, _: &Limit) -> DeviceResult<()> {
        self.frames.push("release");
        self.board.trace.push("screen-release");
        Ok(())
    }
}
struct DisplayPlug(Arc<Display>, bool);
impl Family<dyn ScreenDevice> for DisplayPlug {
    fn is_status_display(&self) -> bool {
        self.1
    }
    fn name(&self) -> &str {
        "Screen"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(vec![found("screen")])
    }
    fn open(&self, _: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn ScreenDevice>>> {
        self.0.frames.push("connect");
        Ok(Some(self.0.clone()))
    }
}
struct Renderer;
impl ScreenRenderer for Renderer {
    fn render_jpeg(&mut self, input: &ScreenInput<'_>) -> Arc<[u8]> {
        Arc::from([u8::from(input.media.is_some())])
    }
    fn render_pixels(&mut self, _: &ScreenInput<'_>) -> &[u8] {
        &[]
    }
    fn next_change(&self, i: &ScreenInput<'_>) -> Duration {
        if i.config.face == ScreenFace::Image { ms(30) } else { Duration::MAX }
    }
}
struct Picture;
impl ScreenMedia for Picture {
    fn frame_count(&self) -> usize {
        1
    }
    fn duration(&self) -> Duration {
        Duration::ZERO
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
impl MediaLoader for Picture {
    fn load(&self, _: &[u8], _: &Stop) -> Result<Arc<dyn ScreenMedia>, String> {
        Ok(Arc::new(Picture))
    }
    fn inspect(&self, _: &[u8], _: &Stop) -> Result<MediaInfo, String> {
        Ok(MediaInfo { width: 10, height: 20, frame_count: 1 })
    }
}
fn display(r: &Rig, stall: Option<Stop>, store: Arc<Store>) -> Arc<Display> {
    let d = Arc::new(Display { board: r.board.clone(), frames: Trace::default(), stall });
    let mut screens = screens(r, vec![Arc::new(DisplayPlug(d.clone(), false))], store);
    assert!(r.host.worker("fake screen", move |run| screens.work(run)).is_ok());
    d
}
fn screens(r: &Rig, families: Vec<Arc<dyn Family<dyn ScreenDevice>>>, files: Arc<Store>) -> Screens {
    let (hub, loader) = (r.hub.clone(), Arc::new(Picture));
    Screens { hub, families, files, loader, renderer: || Box::new(Renderer), threads: Default::default() }
}
fn lights(r: &Rig, families: Vec<Arc<dyn Family<dyn LightingDevice>>>) -> Lights {
    Lights { hub: r.hub.clone(), families, effects: r.engine.clone(), threads: Default::default() }
}
#[test]
fn screen_resends_stills_each_second_and_restarts_after_resume() {
    let mut r = Rig::new();
    let d = display(&r, None, Arc::default());
    r.start();
    until(|| d.frames.count("frame") >= 2);
    assert_eq!(d.frames.count("brightness"), 1);
    assert!(r.host.halt(Reason::Suspend));
    until(|| d.frames.has("dispose"));
    assert!(!r.is_left());
    d.frames.tail(&["release", "dispose"]);
    r.host.resume();
    until(|| {
        r.host.poll();
        d.frames.count("brightness") == 2
    });
    assert_eq!(d.frames.count("connect"), 2);
    assert!(r.host.halt(Reason::Stop));
    until(|| d.frames.count("release") == 2);
}
/// Nobody knows whether a screen writes its brightness down every time, and then its memory would wear out.
#[test]
fn a_slider_reaches_the_screen_when_it_has_come_to_rest() {
    let mut r = Rig::new();
    let d = display(&r, None, Arc::default());
    r.start();
    until(|| d.frames.count("brightness") == 1);
    for brightness in 10..30 {
        Arc::make_mut(&mut lock(&r.hub.settings).config).screen.brightness = brightness;
        let frames = d.frames.count("frame");
        r.clock.advance(300);
        if brightness % 5 == 0 {
            r.clock.advance(699);
            until(|| d.frames.count("frame") > frames);
        }
    }
    thread::sleep(ms(60));
    assert_eq!(d.frames.count("brightness"), 1);
    until(|| {
        r.clock.advance(500);
        d.frames.count("brightness") == 2
    });
    assert!(r.host.halt(Reason::Stop));
}
#[test]
fn saved_picture_is_retried_when_library_finishes_loading() {
    let mut r = Rig::new();
    Arc::make_mut(&mut lock(&r.hub.settings).config).screen =
        ScreenConfig { media_id: Some(ID.into()), face: ScreenFace::Image, ..Default::default() };
    let store = Arc::<Store>::default();
    store.loading.store(true, SeqCst);
    let d = display(&r, None, store.clone());
    r.start();
    until(|| r.has_alert("media-error"));
    store.loading.store(false, SeqCst);
    r.clock.advance(1000);
    until(|| d.frames.has("picture"));
    assert_eq!(store.reads.load(SeqCst), 2);
    assert!(!r.has_alert("media-error"));
}
struct Source;
impl SensorSource for Source {
    fn sensors(&self) -> Vec<SensorInfo> {
        vec![SensorInfo::new(ids::CPU_TEMPERATURE, "CPU", SensorKind::Temperature)]
    }
    fn read_into(&mut self, values: &mut Values) {
        values.insert(ids::CPU_TEMPERATURE.into(), 55.);
    }
}
#[test]
fn sensor_worker_is_idle_while_blocked_and_feeds_cooling_afterwards() {
    let mut r = Rig::new();
    let hub = r.hub.clone();
    r.clients.running.store(true, SeqCst);
    r.start();
    until(|| r.hub.blocked.load(SeqCst));
    let worker = r.host.worker("test sensors", move |run| peripheral::sensors(&hub, || vec![Box::new(Source)], run));
    assert!(lock(&r.hub.external).sensors.values.is_empty());
    r.clients.running.store(false, SeqCst);
    r.host.poll();
    until(|| r.state().values.get(ids::CPU_TEMPERATURE) == Some(&55.));
    assert!(r.host.halt(Reason::Stop));
    assert!(worker.is_ok_and(|t| t.join().is_ok()));
}
#[test]
fn hanging_lighting_screen_and_sensor_workers_do_not_hold_up_cooling_or_handoff() {
    let mut r = Rig::new();
    let gate = Stop::new();
    let g = gate.clone();
    r.board.on(move |op, _| {
        if op == "show" {
            g.wait(ms(6500));
        }
        Ok(())
    });
    let display = display(&r, Some(gate.clone()), Arc::default());
    let mut lights = lights(&r, vec![]);
    let lights = r.host.worker("fake lights", move |run| lights.work(run));
    let sensor_gate = gate.clone();
    let sensor = r.host.worker("stalled sensor", move |_| {
        sensor_gate.wait(ms(6500));
    });
    r.start();
    until(|| r.trace.has("show") && display.frames.has("frame"));
    until(|| r.trace.count("read") >= 2);
    let start = Instant::now();
    assert!(r.host.halt(Reason::Stop));
    assert!(start.elapsed() < SECOND);
    assert!(!r.is_left());
    gate.request();
    assert!(lights.is_ok_and(|t| t.join().is_ok()));
    assert!(sensor.is_ok_and(|t| t.join().is_ok()));
}
#[test]
fn a_separate_light_disconnect_reopens_only_that_family() {
    let mut r = Rig::new();
    let lamp = Board::new(Arc::default());
    lamp.on(|op, _| if op == "show" { Err(DeviceError::lost("lamp gone")) } else { Ok(()) });
    let mut lights = lights(&r, vec![Arc::new(LampPlug(lamp.clone()))]);
    let worker = r.host.worker("test lamps", move |run| lights.work(run));
    r.start();
    until(|| lamp.trace.has("dispose") && r.trace.has("target"));
    lamp.clear();
    r.clock.advance(1000);
    until(|| lamp.trace.count("show") >= 2);
    assert_eq!(r.trace.count("connect"), 1);
    assert_eq!(r.trace.count("dispose"), 0);
    assert!(r.host.halt(Reason::Stop));
    assert!(worker.is_ok_and(|t| t.join().is_ok()));
    until(|| lamp.trace.count("dispose") == 2);
}

#[test]
fn a_status_display_is_independent_of_the_pump_screen() {
    let mut r = Rig::new();
    {
        let mut settings = lock(&r.hub.settings);
        let config = Arc::make_mut(&mut settings.config);
        config.screen.enabled = false;
        config.general.fahrenheit = true;
    }
    let d = Arc::new(Display { board: r.board.clone(), frames: Trace::default(), stall: None });
    let mut screens = screens(&r, vec![Arc::new(DisplayPlug(d.clone(), true))], Arc::default());
    assert!(r.host.worker("status display", move |run| screens.work(run)).is_ok());
    r.start();
    until(|| d.frames.has("status-f"));
    assert!(lock(&r.hub.screens).values().any(|d| d.kind == nocue_core::state::DeviceKind::Accessory));
    assert!(r.host.halt(Reason::Stop));
    until(|| d.frames.has("dispose"));
    assert!(!d.frames.has("frame") && !d.frames.has("brightness"));
    d.frames.tail(&["release", "dispose"]);
}

#[test]
fn a_disabled_screen_never_connects() {
    let mut r = Rig::new();
    Arc::make_mut(&mut lock(&r.hub.settings).config).screen.enabled = false;
    let d = display(&r, None, Arc::default());
    r.start();
    until(|| r.trace.has("target"));
    assert!(r.host.halt(Reason::Stop));
    assert!(d.frames.all().is_empty());
}
#[test]
fn the_screen_does_not_release_until_cooling_has_confirmed() {
    let mut r = Rig::new();
    let d = display(&r, None, Arc::default());
    r.start();
    until(|| d.frames.has("frame") && r.trace.has("target"));
    assert!(r.host.halt(Reason::Stop));
    until(|| r.trace.has("screen-release"));
    let calls = r.trace.all();
    let confirmed = calls.iter().position(|s| s == "rescue");
    let released = calls.iter().position(|s| s == "screen-release");
    assert!(confirmed.is_some() && confirmed < released);
}

#[test]
fn failed_sensor_factory_raises_a_warning_and_preserves_cooling() {
    let mut r = Rig::new();
    let hub = r.hub.clone();
    let worker = r.host.worker("failed sensors", move |run| peripheral::sensors(&hub, || panic!("sensors unavailable"), run));
    r.start();
    until(|| r.has_alert("sensor-failed") && r.trace.has("target"));
    assert_eq!(r.state().cooling, CoolingStatus::Normal);
    assert!(r.host.halt(Reason::Stop));
    assert!(worker.is_ok_and(|t| t.join().is_ok()));
}
/// What a service is made of, without any device.
pub(super) fn parts(r: &Rig) -> crate::Parts {
    crate::Parts {
        firmware: None,
        lights: vec![],
        screens: vec![],
        meters: vec![],
        keys: vec![],
        sensors: Vec::new,
        strangers: Box::new(Vec::new),
        controller: r.fleet(vec![]).controller,
        profiles: r.engine.clone(),
        effects: r.engine.clone(),
        media_loader: Arc::new(Picture),
        renderer: || Box::new(Renderer),
        memory_driver_installed: || true,
        settings: Arc::new(Store::default()),
        media: Arc::new(Store::default()),
        log: r.log.clone(),
        serve: Box::new(|_| unreachable!()),
    }
}
#[test]
fn the_pipe_guard_is_dropped_after_cooling_is_confirmed() {
    struct Server(Arc<Trace>);
    impl Drop for Server {
        fn drop(&mut self) {
            self.0.push("pipe-stopped");
        }
    }
    let r = Rig::new();
    r.guard();
    let trace = r.trace.clone();
    let display = Arc::new(Display { board: r.board.clone(), frames: Trace::default(), stall: None });
    let parts = crate::Parts {
        screens: vec![Arc::new(DisplayPlug(display, false))],
        sensors: || vec![Box::new(Source)],
        strangers: Box::new(|| vec![Stranger { kind: None, name: "Corsair device 0001".into() }]),
        serve: Box::new(move |handler| {
            let response = handler.handle(nocue_core::ipc::Request::Info, None);
            assert!(matches!(response.0, nocue_core::ipc::Response::Info(_)));
            trace.push("pipe-started");
            Ok(Box::new(Server(trace)))
        }),
        ..parts(&r)
    };
    let result = crate::runtime::drive(&r.host, vec![r.both.clone()], parts, false, || {
        r.host.poll();
        until(|| r.trace.has("pipe-started") && r.trace.has("target") && r.state().strangers.len() == 1);
        assert!(r.host.halt(Reason::Stop));
        Ok(())
    });
    assert_eq!(result, Ok(0));
    until(|| r.trace.has("pipe-stopped"));
    let calls = r.trace.all();
    let confirmed = calls.iter().position(|s| s == "rescue");
    let closed = calls.iter().position(|s| s == "pipe-stopped");
    assert!(confirmed.is_some() && confirmed < closed);
}

/// A mouse: lights, a battery and settings, behind a receiver.
struct Mouse {
    id: DeviceIdentity,
    zones: Vec<LedZone>,
    calls: Trace,
    speed: Mutex<OptionValue>,
    /// Whoever has it open loses the connection.
    gone: AtomicBool,
}
impl Mouse {
    fn new() -> Arc<Self> {
        let zones = vec![LedZone { id: "logo".into(), name: "Logo".into(), shape: LedShape::Dot, offset: 0, count: 1, places: vec![] }];
        let id = DeviceIdentity { id: "mouse:1".into(), name: "Mouse".into(), firmware: None, is_tested: false };
        Arc::new(Self { id, zones, calls: Trace::default(), speed: Mutex::new(OptionValue::Number(800)), gone: false.into() })
    }
}
impl Device for Mouse {
    fn identity(&self) -> &DeviceIdentity {
        &self.id
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::Mouse)
    }
    fn close(&self) {
        self.calls.push("close");
    }
    fn options(&self) -> Vec<DeviceOption> {
        vec![DeviceOption {
            id: "dpi".into(),
            name: "Sensitivity".into(),
            group: String::new(),
            kind: OptionKind::Number { min: 100, max: 8000, step: 100, unit: "DPI".into() },
            value: lock(&self.speed).clone(),
            usual: OptionValue::Number(800),
            is_kept: true,
            reopens: false,
        }]
    }
    fn set_option(&self, id: &str, value: &OptionValue, _: &Limit) -> DeviceResult<()> {
        self.calls.push(&format!("{id} {value:?}"));
        *lock(&self.speed) = value.clone();
        Ok(())
    }
}
impl LightingDevice for Mouse {
    fn zones(&self) -> &[LedZone] {
        &self.zones
    }
    fn led_count(&self) -> usize {
        1
    }
    fn max_fps(&self) -> u32 {
        30
    }
    fn show(&self, _: &[Rgb], _: &Limit) -> DeviceResult<()> {
        self.calls.push("show");
        if self.gone.load(SeqCst) { Err(DeviceError::lost("gone")) } else { Ok(()) }
    }
}
/// The same mouse once more, for its battery. It leaves the settings to the lights.
struct Battery(Arc<Mouse>);
impl Device for Battery {
    fn identity(&self) -> &DeviceIdentity {
        &self.0.id
    }
    fn kind(&self) -> Option<DeviceKind> {
        Some(DeviceKind::Mouse)
    }
    fn close(&self) {}
}
impl MeterDevice for Battery {
    fn read(&self, _: &Limit) -> DeviceResult<Vec<Measured>> {
        if self.0.gone.load(SeqCst) {
            return Err(DeviceError::lost("gone"));
        }
        Ok(vec![Measured { id: "battery".into(), name: "Battery".into(), kind: SensorKind::Battery, value: 81. }])
    }
}
/// Finds it for as long as it is switched on.
struct Receiver(Arc<Mouse>, AtomicBool);
impl Receiver {
    fn child(&self) -> DeviceResult<Vec<Found>> {
        let found = Found { id: "mouse:1".into(), name: "Mouse".into(), parent: Some("receiver".into()), is_tested: false };
        Ok(vec![found])
    }
    fn is_on(&self) -> bool {
        self.1.load(SeqCst)
    }
}
impl Family<dyn LightingDevice> for Receiver {
    fn name(&self) -> &str {
        "Receiver"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.child()
    }
    fn open(&self, _: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        Ok(self.is_on().then(|| self.0.clone() as Arc<dyn LightingDevice>))
    }
}
impl Family<dyn MeterDevice> for Receiver {
    fn name(&self) -> &str {
        "Receiver"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.child()
    }
    fn open(&self, _: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        Ok(self.is_on().then(|| Arc::new(Battery(self.0.clone())) as Arc<dyn MeterDevice>))
    }
}

#[test]
fn a_device_with_several_jobs_is_one_device_and_a_wireless_one_comes_and_goes() {
    let mut r = Rig::new();
    let receiver = Arc::new(Receiver(Mouse::new(), false.into()));
    let mut lights = lights(&r, vec![receiver.clone()]);
    assert!(r.host.worker("lights", move |run| lights.work(run)).is_ok());
    let (hub, meters) = (r.hub.clone(), vec![receiver.clone() as Arc<dyn Family<dyn MeterDevice>>]);
    assert!(r.host.worker("meters", move |run| peripheral::meters(&hub, &meters, run)).is_ok());
    r.start();
    until(|| r.trace.has("target"));
    let mouse = || r.state().devices.iter().find(|d| d.id == "mouse:1").cloned();
    thread::sleep(ms(300));
    // It is switched off, and that is no problem.
    assert!(mouse().is_none() && !r.log.all().iter().any(|line| line.contains("Mouse")), "{:?}", r.log.all());
    receiver.1.store(true, SeqCst);
    until(|| {
        r.clock.advance(500);
        mouse().is_some_and(|m| m.zones.len() == 1) && r.state().values.contains_key("mouse:1/battery")
    });
    let state = r.state();
    assert_eq!(state.devices.iter().filter(|d| d.id == "mouse:1").count(), 1);
    let one = mouse().unwrap();
    assert_eq!((one.kind, one.parent.as_deref(), one.options.len()), (DeviceKind::Mouse, Some("receiver"), 1));
    assert_eq!(state.values.get("mouse:1/battery"), Some(&81.));
    // A setting is told once, by whoever reports it.
    let faster = DeviceConfig { options: [("dpi".to_owned(), OptionValue::Number(1600))].into(), ..Default::default() };
    Arc::make_mut(&mut lock(&r.hub.settings).config).devices.insert("mouse:1".into(), faster);
    until(|| {
        r.clock.advance(200);
        mouse().is_some_and(|m| m.options[0].value == OptionValue::Number(1600))
    });
    let told = || receiver.0.calls.all().iter().filter(|call| call.starts_with("dpi")).count();
    assert_eq!(told(), 1);
    // The mouse has a button for that as well. What the user does there is a setting like any other, and nobody tells the mouse again.
    *lock(&receiver.0.speed) = OptionValue::Number(400);
    until(|| {
        r.clock.advance(500);
        mouse().is_some_and(|m| m.options[0].value == OptionValue::Number(400)) && !lock(&r.hub.changed).is_empty()
    });
    // Until the disk has it the settings say something else, and that must not count.
    let shown = receiver.0.calls.count("show");
    for n in 1..=3 {
        // Lights that do not move are shown again now and then.
        r.clock.advance(2100);
        until(|| receiver.0.calls.count("show") >= shown + n || told() != 1);
    }
    assert_eq!((told(), lock(&receiver.0.speed).clone()), (1, OptionValue::Number(400)));
    let store = Arc::<Store>::default();
    crate::runtime::settings(r.host.clone(), store.clone());
    until(|| store.current().config.devices.get("mouse:1").is_some_and(|d| d.options.get("dpi") == Some(&OptionValue::Number(400))));
    r.clock.advance(1000);
    thread::sleep(ms(50));
    assert_eq!(told(), 1);
    assert!(r.host.halt(Reason::Stop));
}

/// The same mouse at a cable. Whoever pulls it out does not want to hear that something is wrong with it.
struct Cable(Receiver);
impl Family<dyn LightingDevice> for Cable {
    fn name(&self) -> &str {
        "Cable"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        let found = self.0.child()?.into_iter().map(|found| Found { parent: None, ..found });
        Ok(found.filter(|_| self.0.is_on()).collect())
    }
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        self.0.open(id, options, limit)
    }
}
impl Family<dyn MeterDevice> for Cable {
    fn name(&self) -> &str {
        "Cable"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Family::<dyn LightingDevice>::find(self)
    }
    fn open(&self, id: &str, options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        self.0.open(id, options, limit)
    }
}

#[test]
fn a_device_that_was_unplugged_is_gone_and_comes_back() {
    let mut r = Rig::new();
    let cable = Arc::new(Cable(Receiver(Mouse::new(), true.into())));
    let mut lights = lights(&r, vec![cable.clone()]);
    assert!(r.host.worker("lights", move |run| lights.work(run)).is_ok());
    let (hub, meters) = (r.hub.clone(), vec![cable.clone() as Arc<dyn Family<dyn MeterDevice>>]);
    assert!(r.host.worker("meters", move |run| peripheral::meters(&hub, &meters, run)).is_ok());
    r.start();
    let mouse = || r.state().devices.iter().find(|d| d.id == "mouse:1").cloned();
    let has_all = || mouse().is_some_and(|m| m.connected && m.zones.len() == 1) && r.state().values.contains_key("mouse:1/battery");
    for turn in 1..=2 {
        until(|| {
            r.clock.advance(500);
            has_all()
        });
        // Its connection breaks first, and only then is it clear that it is not there.
        cable.0.1.store(false, SeqCst);
        cable.0.0.gone.store(true, SeqCst);
        until(|| {
            r.clock.advance(500);
            mouse().is_none()
        });
        r.clock.advance(5000);
        thread::sleep(ms(300));
        assert!(mouse().is_none() && !r.state().values.contains_key("mouse:1/battery"));
        let gone = || r.log.all().iter().filter(|line| *line == "Mouse is no longer there.").count();
        assert_eq!(gone(), turn, "{:?}", r.log.all());
        cable.0.0.gone.store(false, SeqCst);
        cable.0.1.store(true, SeqCst);
    }
    assert!(r.host.halt(Reason::Stop));
}

struct Keyboard {
    id: DeviceIdentity,
    keys: Vec<KeyInfo>,
    taken: Mutex<Vec<BTreeSet<String>>>,
    events: Mutex<Vec<KeyEvent>>,
    /// How often somebody has waited for a key.
    waits: AtomicUsize,
}
impl Device for Keyboard {
    fn identity(&self) -> &DeviceIdentity {
        &self.id
    }
    fn close(&self) {}
}
impl KeyDevice for Keyboard {
    fn keys(&self) -> &[KeyInfo] {
        &self.keys
    }
    fn needs_hands(&self) -> bool {
        true
    }
    fn take_keys(&self, ids: &BTreeSet<String>, _: &Limit) -> DeviceResult<()> {
        lock(&self.taken).push(ids.clone());
        Ok(())
    }
    fn next_key(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        self.waits.fetch_add(1, SeqCst);
        while limit.check().is_ok() {
            if let Some(event) = lock(&self.events).pop() {
                return Ok(Some(event));
            }
            thread::sleep(ms(2));
        }
        Ok(None)
    }
}
struct KeyPlug(Arc<Keyboard>);
impl Family<dyn KeyDevice> for KeyPlug {
    fn name(&self) -> &str {
        "Keyboards"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(vec![found("keyboard")])
    }
    fn open(&self, _: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn KeyDevice>>> {
        Ok(Some(self.0.clone()))
    }
}
/// The app of one user.
pub(super) struct Hand(u32, pub(super) AtomicBool, Mutex<Vec<KeyNews>>);
impl Hand {
    pub(super) fn of(session: u32) -> Arc<Self> {
        Arc::new(Self(session, true.into(), Mutex::default()))
    }
    fn pressed(&self) -> usize {
        lock(&self.2).len()
    }
}
impl Hands for Hand {
    fn session(&self) -> u32 {
        self.0
    }
    fn tell(&self, news: &KeyNews) -> bool {
        lock(&self.2).push(news.clone());
        true
    }
    fn is_there(&self) -> bool {
        self.1.load(SeqCst)
    }
}

fn keyboard_worker(r: &Rig, session: fn() -> u32) -> Arc<Keyboard> {
    let key = |id: &str, usual| KeyInfo { id: id.into(), name: id.into(), usual, is_dial: false, place: None };
    let id = DeviceIdentity { id: "keyboard".into(), name: "Keyboard".into(), firmware: None, is_tested: false };
    let keys = vec![key("dial", Some(Press::VolumeUp)), key("g1", None)];
    let keyboard = Arc::new(Keyboard { id, keys, taken: Mutex::default(), events: Mutex::default(), waits: 0.into() });
    let families: Vec<Arc<dyn Family<dyn KeyDevice>>> = vec![Arc::new(KeyPlug(keyboard.clone()))];
    let mut keys = Keys { hub: r.hub.clone(), families, threads: Default::default(), session };
    assert!(r.host.worker("keys", move |run| keys.work(run)).is_ok());
    keyboard
}

#[test]
fn a_session_switch_during_a_key_read_discards_the_ambiguous_press() {
    static SESSION: AtomicU32 = AtomicU32::new(1);
    let mut r = Rig::new();
    let keyboard = keyboard_worker(&r, || SESSION.swap(2, SeqCst));
    let (one, two) = (Hand::of(1), Hand::of(2));
    r.hub.desk.lend(one.clone(), KeyJobs::new());
    r.hub.desk.lend(two.clone(), KeyJobs::new());
    // The first poll spans the session change. The second is wholly in session two.
    lock(&keyboard.events).extend([KeyEvent { key: 0, change: KeyChange::Clicked }; 2]);
    r.start();
    until(|| keyboard.waits.load(SeqCst) >= 3);
    assert_eq!((one.pressed(), two.pressed()), (0, 1));
    assert!(r.host.halt(Reason::Stop));
}

#[test]
fn a_release_goes_to_the_app_that_received_the_press() {
    let mut r = Rig::new();
    let keyboard = keyboard_worker(&r, || 1);
    let (old, new) = (Hand::of(1), Hand::of(1));
    r.hub.desk.lend(old.clone(), KeyJobs::new());
    lock(&keyboard.events).push(KeyEvent { key: 0, change: KeyChange::Down });
    r.start();
    until(|| old.pressed() == 1);
    // A different set of assignments shows when the listener has noticed the replacement.
    r.hub.desk.lend(new.clone(), KeyJobs::from([("keyboard".into(), ["g1".to_owned()].into())]));
    until(|| lock(&keyboard.taken).last().is_some_and(|taken| taken.contains("g1")));
    lock(&keyboard.events).push(KeyEvent { key: 0, change: KeyChange::Up });
    until(|| old.pressed() == 2 || new.pressed() > 0);
    assert_eq!(new.pressed(), 0);
    assert_eq!(lock(&old.2)[1].change, KeyChange::Up);
    assert!(r.host.halt(Reason::Stop));
}

/// Two users are signed in, each with an app and keys of their own. And without anybody who could press something the keyboard keeps its keys.
#[test]
fn keys_go_to_the_app_of_whoever_sits_in_front_of_the_pc() {
    static SEEN: AtomicU32 = AtomicU32::new(1);
    let mut r = Rig::new();
    let keyboard = keyboard_worker(&r, || SEEN.load(SeqCst));
    r.start();
    until(|| r.state().devices.iter().any(|d| d.id == "keyboard" && d.keys.len() == 2));
    thread::sleep(ms(300));
    assert_eq!(keyboard.waits.load(SeqCst), 0);
    let press = |key: usize| lock(&keyboard.events).push(KeyEvent { key, change: KeyChange::Clicked });

    let (one, two) = (Hand::of(1), Hand::of(2));
    let jobs = |keys: &[&str]| KeyJobs::from([("keyboard".to_owned(), keys.iter().map(|k| (*k).to_owned()).collect())]);
    // A key that it does not have is not taken.
    r.hub.desk.lend(one.clone(), jobs(&["g1", "escape"]));
    r.hub.desk.lend(two.clone(), jobs(&[]));
    press(0);
    until(|| one.pressed() == 1);
    let news = lock(&one.2)[0].clone();
    assert_eq!((news.key.as_str(), news.usual, news.change), ("dial", Some(Press::VolumeUp), KeyChange::Clicked));
    assert_eq!(lock(&keyboard.taken).last(), Some(&["g1".to_owned()].into()));
    // Somebody else takes the chair while a key is down. Whoever was told so hears that it is not any more, or something would stay pressed there.
    let hold = |key: usize| lock(&keyboard.events).push(KeyEvent { key, change: KeyChange::Down });
    hold(1);
    until(|| one.pressed() == 2);
    SEEN.store(2, SeqCst);
    until(|| one.pressed() == 3);
    let changes = |hand: &Hand| lock(&hand.2).iter().map(|news| (news.key.clone(), news.change)).collect::<Vec<_>>();
    assert_eq!(changes(&one)[1..], [KeyChange::Down, KeyChange::Up].map(|change| ("g1".to_owned(), change)));
    until(|| lock(&keyboard.taken).last().is_some_and(BTreeSet::is_empty));
    press(1);
    until(|| two.pressed() == 1);
    // iCUE comes, or the PC goes to sleep.
    hold(0);
    until(|| two.pressed() == 2);
    r.clients.running.store(true, SeqCst);
    r.host.poll();
    until(|| two.pressed() == 3);
    assert_eq!(changes(&two)[1..], [KeyChange::Down, KeyChange::Up].map(|change| ("dial".to_owned(), change)));
    r.clients.running.store(false, SeqCst);
    r.host.poll();
    until(|| {
        r.host.active().is_some() || {
            r.host.poll();
            false
        }
    });
    until(|| r.state().devices.iter().any(|d| d.id == "keyboard"));
    assert_eq!(one.pressed(), 3);
    // The app ends. From then on nobody waits for a key, so the keyboard has them back.
    two.1.store(false, SeqCst);
    SEEN.store(1, SeqCst);
    until(|| lock(&keyboard.taken).last() == Some(&["g1".to_owned()].into()));
    one.1.store(false, SeqCst);
    until(|| lock(&keyboard.taken).last().is_some_and(BTreeSet::is_empty));
    thread::sleep(ms(600));
    let waits = keyboard.waits.load(SeqCst);
    thread::sleep(ms(600));
    assert_eq!(keyboard.waits.load(SeqCst), waits);
    assert!(!r.log.all().iter().any(|line| line.contains("dial") || line.contains("g1")), "what is pressed is nobody's business");
    assert!(r.host.halt(Reason::Stop));
}

#[test]
fn one_panicking_family_does_not_strand_earlier_or_later_coolers() {
    struct FamilyProbe(&'static str, AtomicBool);
    impl Family<dyn CoolingDevice> for FamilyProbe {
        fn name(&self) -> &str {
            self.0
        }
        fn find(&self) -> DeviceResult<Vec<Found>> {
            assert!(!self.1.swap(false, SeqCst), "discovery failed");
            Ok(vec![found(self.0)])
        }
        fn open(&self, _: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn CoolingDevice>>> {
            unreachable!()
        }
    }
    impl CoolerRescue for FamilyProbe {
        nothing_else!();
        fn hand_back(&self, _: Which, _: &Limit) -> Handback {
            unreachable!()
        }
    }
    let r = Rig::new();
    let mut fleet = r.fleet(vec![
        Arc::new(FamilyProbe("first", false.into())),
        Arc::new(FamilyProbe("second", true.into())),
        Arc::new(FamilyProbe("third", false.into())),
    ]);
    assert_eq!(fleet.newcomers().len(), 2);
    assert_eq!(fleet.known, ["first".to_owned(), "third".to_owned()].into());
    assert!(r.has_alert("cooler-discovery"));
    let retry = fleet.newcomers();
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0].number, 2);
    assert!(!r.has_alert("cooler-discovery"));
    assert!(fleet.newcomers().is_empty());
}

#[test]
fn settings_dependent_workers_wait_for_the_saved_values_while_cooling_can_start() {
    let mut r = Rig::new();
    lock(&r.hub.settings).usable = false;
    let called = Stop::new();
    let seen = called.clone();
    let hub = r.hub.clone();
    let job = r.host.configured_job("test lighting", move |run| {
        assert!(!lock(&hub.settings).config.lighting.enabled);
        seen.request();
        run.stop.wait(SECOND);
    });
    let thread = job.start().unwrap();
    r.start();
    // While consent and profiles are loading, only the protective duty is allowed.
    until(|| r.trace.has("full"));
    assert!(!r.trace.has("target"));
    assert!(!called.wait(ms(180)));
    {
        let mut settings = lock(&r.hub.settings);
        Arc::make_mut(&mut settings.config).lighting.enabled = false;
        settings.usable = true;
    }
    assert!(called.wait(SECOND * 3));
    until(|| r.trace.has("target"));
    assert!(r.host.halt(Reason::Stop));
    thread.join().unwrap();
}

#[test]
fn shutdown_waits_for_detached_device_cleanup_but_only_within_the_budget() {
    for stuck in [false, true] {
        let r = Rig::new();
        r.guard();
        let parts = crate::Parts { serve: Box::new(|_| Ok(Box::new(()))), ..parts(&r) };
        let release = Stop::new();
        let wait = release.clone();
        let finished = Arc::new(AtomicBool::new(false));
        let flag = finished.clone();
        let result = crate::runtime::drive(&r.host, vec![], parts, false, || {
            r.host.poll();
            assert!(r.host.halt(Reason::Stop));
            let active = r.hub.devices_running.clone();
            thread::spawn(move || {
                let _active = active;
                wait.wait(if stuck { SECOND * 10 } else { ms(30) });
                flag.store(true, SeqCst);
            });
            Ok(())
        });
        assert_eq!(result, Ok(0));
        assert_eq!(finished.load(SeqCst), !stuck);
        release.request();
        until(|| finished.load(SeqCst));
    }
}
