// SPDX-License-Identifier: GPL-3.0-or-later
//! Real pipes with random names, on one side or both a program that behaves badly.
use std::{
    io,
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    color::Rgb,
    config::{CoolingConfig, GeneralConfig, LightingConfig, NoCueConfig, ScreenConfig, ScreenFace},
    ipc::{Handler, MAX_MEDIA_BYTES, MAX_MESSAGE_BYTES, MediaItem, Reply, Request, Response, ServiceClient, ServiceEvent, ServiceInfo},
    key::{Hands, KeyChange, KeyJobs, KeyNews, Press},
    scene::{Cue, Cued, Scene},
    state::{Alert, AlertLevel, CoolingStatus, SystemState},
    store::Log,
};

use crate::{
    client::{Client, Times},
    lock,
    pipe::{self, Ends, Event, Listener},
    server::{Limits, Server},
    wire::{self, Kind, VERSION},
};

const SECOND: Duration = Duration::from_secs(1);
const LONG: Duration = Duration::from_secs(15);

fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

fn new_name() -> String {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    format!("noCUE.Test.{}.{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed))
}

/// Short enough for a test, long enough for a PC that is busy with a build.
fn limits() -> Limits {
    Limits { greeting: SECOND, message: SECOND, file: SECOND, push: SECOND, pause: ms(50), ..Limits::SERVICE }
}

fn times() -> Times {
    Times { greeting: SECOND, quiet: 5 * SECOND, message: 5 * SECOND, answer: LONG, slow_answer: LONG, pause: ms(20), mismatch: ms(50) }
}

fn until(what: &str, condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < LONG, "waited in vain: {what}");
        thread::sleep(ms(5));
    }
}

/// Opens once and for all.
#[derive(Default)]
struct Gate(Mutex<bool>, Condvar);

impl Gate {
    fn open(&self) {
        *lock(&self.0) = true;
        self.1.notify_all();
    }

    fn pass(&self) {
        let _ = self.1.wait_timeout_while(lock(&self.0), 2 * LONG, |open| !*open);
    }
}

#[derive(Default)]
struct Notes(Mutex<Vec<String>>);

impl Log for Notes {
    fn event(&self, line: &str) {
        lock(&self.0).push(line.into());
    }
    fn problem(&self, line: &str) {
        lock(&self.0).push(line.into());
    }
    fn keep_out(&self, _: &str) {}
    fn recent(&self) -> String {
        lock(&self.0).join("\n")
    }
    fn finish(&self, _: Duration) {}
}

type Before = Box<dyn Fn(&Request) + Send + Sync>;

type Asked<T> = (Arc<dyn Hands>, Vec<T>);

/// Keeps what it is given and answers every request in its own way.
#[derive(Default)]
struct Service {
    config: Mutex<Arc<NoCueConfig>>,
    loading: AtomicBool,
    state: Mutex<Arc<SystemState>>,
    pictures: Mutex<Vec<(MediaItem, Vec<u8>)>>,
    asked: Mutex<Vec<Request>>,
    before: OnceLock<Before>,
    hands: Mutex<Vec<(Arc<dyn Hands>, KeyJobs)>>,
    cued: Mutex<Vec<Asked<String>>>,
    cued_since: Mutex<Vec<Asked<Cued>>>,
}

impl Service {
    fn new() -> Arc<Self> {
        Arc::default()
    }

    fn before(self: Arc<Self>, action: impl Fn(&Request) + Send + Sync + 'static) -> Arc<Self> {
        assert!(self.before.set(Box::new(action)).is_ok());
        self
    }

    fn set(&self, change: impl FnOnce(&mut NoCueConfig)) -> Reply {
        let mut config = lock(&self.config);
        change(Arc::make_mut(&mut config));
        (Response::Config((**config).clone()), None)
    }

    fn show(&self, profile: &str) {
        *lock(&self.state) = Arc::new(SystemState { active_profile_id: profile.into(), ..Default::default() });
    }

    fn asked(&self) -> usize {
        lock(&self.asked).len()
    }
}

impl Handler for Service {
    fn handle_from(&self, session: Option<u32>, request: Request, file: Option<Vec<u8>>) -> Reply {
        if matches!(request, Request::PauseFirmware(_) | Request::ResumeFirmware(_) | Request::ClearFirmwarePause(_)) && session.is_none() {
            return (Response::Error("No Windows session on firmware request.".into()), None);
        }
        self.handle(request, file)
    }

    fn handle(&self, request: Request, file: Option<Vec<u8>>) -> Reply {
        lock(&self.asked).push(request.clone());
        if let Some(before) = self.before.get() {
            before(&request);
        }
        match request {
            Request::Info => {
                (Response::Info(ServiceInfo { version: "0.1.0".into(), read_only: false, memory_driver_installed: true }), None)
            }
            Request::Config => self.set(|_| {}),
            Request::SetCooling(value) => self.set(|config| config.cooling = value),
            Request::SetLighting(value) => self.set(|config| config.lighting = value),
            Request::Adjust(change) => self.set(|config| change.apply(config)),
            Request::SetScreen(value) => self.set(|config| config.screen = value),
            Request::SetGeneral(value) => self.set(|config| config.general = value),
            Request::ListMedia => (Response::Media(lock(&self.pictures).iter().map(|(item, _)| item.clone()).collect()), None),
            Request::AddMedia { name } => {
                let file = file.unwrap();
                let mut pictures = lock(&self.pictures);
                let id = pictures.len().to_string();
                let item = MediaItem { id, name, width: 1, height: 2, frame_count: 3, bytes: file.len() as u64 };
                pictures.push((item.clone(), file));
                (Response::Added(item), None)
            }
            Request::GetMedia { id } => match lock(&self.pictures).iter().find(|(item, _)| item.id == id) {
                Some((_, file)) => (Response::File, Some(file.clone())),
                None => (Response::Error("There is no such picture.".into()), None),
            },
            Request::DeleteMedia { id } | Request::DiscardMedia { id } => {
                lock(&self.pictures).retain(|(item, _)| item.id != id);
                (Response::Done, None)
            }
            Request::PauseFirmware(_) | Request::ClearFirmwarePause(_) => (Response::Done, None),
            Request::ResumeFirmware(_) => (Response::Text("1.7.12".into()), None),
            Request::StreamZone { .. }
            | Request::Identify { .. }
            | Request::CalibrateFan { .. }
            | Request::CloseIcue
            | Request::ForgetAbsent(_) => (Response::Done, None),
            Request::Hands(_) | Request::Cued(_) | Request::CuedSince(_) => panic!("the pipe answers this one itself"),
            Request::SetScenes(value) => self.set(|config| config.scenes = value),
            Request::SetGroups(value) => self.set(|config| config.groups = value),
            Request::ChooseScene(id) => self.set(|config| config.scene.id = id),
            Request::Restore(value) => self.set(|config| *config = value),
            Request::RestoreIfUnchanged(value) => {
                assert!(file == Some(serde_json::to_vec(&*self.config()).unwrap()));
                self.set(|config| *config = value)
            }
            Request::SetScreenOf { device_id, config: Some(value) } => self.set(|config| _ = config.screens.insert(device_id, value)),
            Request::SetDevice { device_id, config: Some(value) } => self.set(|config| _ = config.devices.insert(device_id, value)),
            Request::SetScreenOf { .. } | Request::SetDevice { .. } => (Response::Done, None),
            Request::Diagnostics => (Response::Text("All is well.".into()), None),
        }
    }

    fn state(&self) -> Arc<SystemState> {
        lock(&self.state).clone()
    }

    fn config(&self) -> Arc<NoCueConfig> {
        lock(&self.config).clone()
    }

    fn ready_config(&self) -> Option<Arc<NoCueConfig>> {
        (!self.loading.load(Ordering::Acquire)).then(|| self.config())
    }

    fn lend(&self, hands: Arc<dyn Hands>, jobs: KeyJobs) {
        lock(&self.hands).push((hands, jobs));
    }

    fn cued(&self, app: Arc<dyn Hands>, scenes: Vec<String>) {
        lock(&self.cued).push((app, scenes));
    }

    fn cued_since(&self, app: Arc<dyn Hands>, scenes: Vec<Cued>) {
        lock(&self.cued_since).push((app, scenes));
    }
}

fn serve(name: &str, service: &Arc<Service>) -> Server {
    serve_with(name, service, limits())
}

fn serve_with(name: &str, service: &Arc<Service>, limits: Limits) -> Server {
    Server::with(name, service.clone(), Arc::new(Notes::default()), limits).unwrap()
}

#[derive(Default)]
struct Heard(Mutex<Vec<ServiceEvent>>);

impl Heard {
    fn statuses(&self) -> String {
        let letter = |event: &ServiceEvent| match event {
            ServiceEvent::Connected => Some('c'),
            ServiceEvent::Disconnected => Some('d'),
            ServiceEvent::VersionMismatch => Some('v'),
            ServiceEvent::State(_) | ServiceEvent::Config(_) | ServiceEvent::Key(_) => None,
        };
        lock(&self.0).iter().filter_map(letter).collect()
    }

    fn last_profile(&self) -> Option<String> {
        lock(&self.0).iter().rev().find_map(|event| match event {
            ServiceEvent::State(state) => Some(state.active_profile_id.clone()),
            _ => None,
        })
    }

    fn last_config(&self) -> Option<Arc<NoCueConfig>> {
        lock(&self.0).iter().rev().find_map(|event| match event {
            ServiceEvent::Config(config) => Some(config.clone()),
            _ => None,
        })
    }

    fn wait_connected(&self) {
        until("a connection", || self.statuses().ends_with('c'));
    }
}

fn client(name: &str) -> (Client, Arc<Heard>) {
    let client = Client::with(name, Box::new(|_| true), times());
    let heard = Arc::new(Heard::default());
    let notes = heard.clone();
    client.listen(Box::new(move |event| lock(&notes.0).push(event)));
    (client, heard)
}

/// A client that sends whatever a test wants.
struct Raw(Ends);

impl Raw {
    /// Greeted by the server. Tries for a while, because places become free with a delay.
    fn connect(name: &str) -> Self {
        let start = Instant::now();
        loop {
            if let Some(raw) = Self::try_connect(name) {
                return raw;
            }
            assert!(start.elapsed() < LONG, "no connection");
            thread::sleep(ms(5));
        }
    }

    fn try_connect(name: &str) -> Option<Self> {
        let mut raw = Self::silent(name)?;
        wire::write_greeting(&mut raw.0.writer, VERSION, Instant::now() + SECOND).ok()?;
        (wire::read_greeting(&mut raw.0.reader, Instant::now() + SECOND).ok()? == VERSION).then_some(raw)
    }

    fn silent(name: &str) -> Option<Self> {
        let start = Instant::now();
        loop {
            match pipe::connect(name) {
                Ok((ends, _)) => return Some(Self(ends)),
                Err(_) if start.elapsed() > SECOND => return None,
                Err(_) => thread::sleep(ms(1)),
            }
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        let _ = self.0.writer.write_all(bytes, Instant::now() + LONG);
    }

    fn message(kind: u32, text: u32, file: u32, rest: &[u8]) -> Vec<u8> {
        [&kind.to_le_bytes()[..], &text.to_le_bytes(), &file.to_le_bytes(), rest].concat()
    }

    fn request(text: &str) -> Vec<u8> {
        Self::message(1, text.len() as u32, 0, text.as_bytes())
    }

    /// The next answer, past any news.
    fn reply(&mut self) -> io::Result<Response> {
        loop {
            let (kind, text, _) = wire::read_message(&mut self.0.reader, LONG, LONG)?;
            if kind == Kind::Reply {
                return Ok(serde_json::from_slice(&text).unwrap());
            }
        }
    }

    fn works(&mut self) -> bool {
        self.send(&Self::request(r#""info""#));
        matches!(self.reply(), Ok(Response::Info(_)))
    }

    /// Reads whatever comes until the server hangs up.
    fn wait_for_the_end(&mut self) {
        let start = Instant::now();
        while self.0.reader.read(&mut [0; 4096], Some(Instant::now() + LONG)).is_ok() {
            assert!(start.elapsed() < LONG, "the server never hung up");
        }
        assert!(start.elapsed() < LONG, "the server never hung up");
    }
}

/// A server that does whatever a test wants with one client after the other.
struct Trap(Listener, Event);

impl Trap {
    fn set(name: &str) -> Self {
        Self(Listener::create(name, true).unwrap(), Event::new().unwrap())
    }

    fn catch(&mut self, name: &str) -> Ends {
        assert!(self.0.accept(&self.1).unwrap());
        #[cfg(target_os = "linux")]
        {
            let _ = name;
            self.0.take_ends().unwrap()
        }
        #[cfg(windows)]
        std::mem::replace(&mut self.0, Listener::create(name, false).unwrap()).into_ends().unwrap()
    }

    fn greet(ends: &mut Ends, version: u16) {
        assert_eq!(wire::read_greeting(&mut ends.reader, Instant::now() + LONG).unwrap(), VERSION);
        wire::write_greeting(&mut ends.writer, version, Instant::now() + LONG).unwrap();
    }
}

#[test]
fn every_request_arrives_and_every_client_hears_the_news() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve(&name, &service);
    let ((first, heard), (second, also_heard)) = (client(&name), client(&name));
    heard.wait_connected();
    also_heard.wait_connected();

    let cooling = CoolingConfig { critical_coolant: 49.0, ..Default::default() };
    let lighting = LightingConfig { brightness: 5, ..Default::default() };
    let screen = ScreenConfig { face: ScreenFace::Clock, rotation: 90, ..Default::default() };
    let general = GeneralConfig { fahrenheit: true };
    let picture: Vec<u8> = (0..MAX_MEDIA_BYTES).map(|n| (n % 251) as u8).collect();
    let item =
        MediaItem { id: "0".into(), name: "cat \u{1F408}.gif".into(), width: 1, height: 2, frame_count: 3, bytes: MAX_MEDIA_BYTES as u64 };
    let all = NoCueConfig {
        cooling: cooling.clone(),
        lighting: lighting.clone(),
        screen: screen.clone(),
        general: general.clone(),
        ..Default::default()
    };
    let mut before = [NoCueConfig::default(), NoCueConfig::default(), NoCueConfig::default()];
    before[0].cooling = cooling.clone();
    before[1] = NoCueConfig { lighting: lighting.clone(), ..before[0].clone() };
    before[2] = NoCueConfig { screen: screen.clone(), ..before[1].clone() };
    let [one, two, three] = before.map(Response::Config);
    let before_scenes = all.clone();
    let scenes = vec![Scene {
        id: "game".into(),
        cues: vec![Cue::Front("game.exe".into()), Cue::Daily { from: 1, until: 2 }],
        ..Default::default()
    }];
    let with_scenes = NoCueConfig { scenes: scenes.clone(), ..all.clone() };

    type File = Option<Vec<u8>>;
    let mouse = nocue_core::firmware::FirmwareTarget { id: "mouse:test-42".into(), pid: 0x1BAC, version: "1.6.26".into() };
    let talk: Vec<(Request, File, Response, File)> = vec![
        (
            Request::Info,
            None,
            Response::Info(ServiceInfo { version: "0.1.0".into(), read_only: false, memory_driver_installed: true }),
            None,
        ),
        (Request::Config, None, Response::Config(NoCueConfig::default()), None),
        (Request::SetCooling(cooling), None, one, None),
        (Request::SetLighting(lighting), None, two, None),
        (Request::SetScreen(screen), None, three, None),
        (Request::SetGeneral(general), None, Response::Config(before_scenes), None),
        (Request::SetScenes(scenes.clone()), None, Response::Config(NoCueConfig { scenes, ..with_scenes.clone() }), None),
        (Request::ChooseScene(None), None, Response::Config(with_scenes), None),
        (Request::Restore(all.clone()), None, Response::Config(all.clone()), None),
        (Request::RestoreIfUnchanged(all.clone()), Some(serde_json::to_vec(&all).unwrap()), Response::Config(all.clone()), None),
        (Request::ListMedia, None, Response::Media(vec![]), None),
        (Request::AddMedia { name: item.name.clone() }, Some(picture.clone()), Response::Added(item.clone()), None),
        (Request::ListMedia, None, Response::Media(vec![item]), None),
        (Request::GetMedia { id: "0".into() }, None, Response::File, Some(picture)),
        (Request::DeleteMedia { id: "0".into() }, None, Response::Done, None),
        (Request::DiscardMedia { id: "0".into() }, None, Response::Done, None),
        (Request::Identify { zone: "a/b".into() }, None, Response::Done, None),
        (Request::CalibrateFan { fan: Some("a/b".into()) }, None, Response::Done, None),
        (Request::CalibrateFan { fan: None }, None, Response::Done, None),
        (Request::CloseIcue, None, Response::Done, None),
        (Request::ForgetAbsent("retired".into()), None, Response::Done, None),
        (Request::PauseFirmware(mouse.clone()), None, Response::Done, None),
        (Request::ResumeFirmware(mouse.clone()), None, Response::Text("1.7.12".into()), None),
        (Request::ClearFirmwarePause(mouse.clone()), None, Response::Done, None),
        (Request::Diagnostics, None, Response::Text("All is well.".into()), None),
    ];
    let asked: Vec<Request> = talk.iter().map(|(request, ..)| request.clone()).collect();
    for (turn, (request, file, response, picture)) in talk.into_iter().enumerate() {
        let client = if turn % 2 == 0 { &first } else { &second };
        let reply = client.call(request.clone(), file);
        assert!(reply == Ok((response, picture)), "{request:?}");
    }
    assert_eq!(*lock(&service.asked), asked);

    let alert = Alert::new("coolant-critical", AlertLevel::Critical, "Too hot.");
    let state = SystemState {
        firmware: nocue_core::firmware::FirmwareState { paused: Some(mouse), ..Default::default() },
        cooling: CoolingStatus::Critical,
        alerts: vec![alert],
        active_profile_id: "x".into(),
        ..Default::default()
    };
    *lock(&service.state) = Arc::new(state.clone());
    for heard in [&heard, &also_heard] {
        until("the new settings", || heard.last_config().is_some_and(|config| *config == all));
        until("the new state", || matches!(lock(&heard.0).last(), Some(ServiceEvent::State(now)) if **now == state));
        assert_eq!(heard.statuses(), "c");
    }
}

#[test]
fn a_refusal_or_a_crash_of_the_handler_costs_neither_the_connection_nor_a_secret() {
    let service = Service::new().before(|request| assert_ne!(*request, Request::Diagnostics, r"secret C:\Users\someone"));
    let (name, notes) = (new_name(), Arc::new(Notes::default()));
    let _server = Server::with(&name, service.clone(), notes.clone(), limits()).unwrap();
    let (client, heard) = client(&name);
    heard.wait_connected();
    assert_eq!(client.call(Request::GetMedia { id: r"..\config.json".into() }, None), Err("There is no such picture.".into()));
    let crash = client.call(Request::Diagnostics, None).unwrap_err();
    assert!(crash.contains("Try again") && !crash.contains("secret"), "{crash}");
    assert!(notes.recent().contains("internal error") && !notes.recent().contains("secret"), "{}", notes.recent());
    // More than a message can hold.
    service.set(|config| config.cooling.active_profile_id = "x".repeat(MAX_MESSAGE_BYTES));
    assert!(client.call(Request::Config, None).unwrap_err().contains("Try again"));
    assert!(client.call(Request::Info, None).is_ok());
    assert_eq!(heard.statuses(), "c");
}

#[test]
fn checked_restore_keeps_two_large_settings_within_their_own_limits() {
    let (name, service) = (new_name(), Service::new());
    service.set(|config| config.cooling.active_profile_id = "x".repeat(MAX_MESSAGE_BYTES * 3 / 4));
    let _server = serve(&name, &service);
    let (client, heard) = client(&name);
    heard.wait_connected();
    let mut config = (*service.config()).clone();
    let baseline = serde_json::to_vec(&config).unwrap();
    config.general.fahrenheit = true;
    let request = Request::RestoreIfUnchanged(config.clone());
    assert!(baseline.len() + serde_json::to_vec(&request).unwrap().len() > MAX_MESSAGE_BYTES);
    assert!(client.call(request, Some(baseline)) == Ok((Response::Config(config), None)));
}

#[test]
fn a_picture_goes_with_exactly_one_kind_of_request() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve(&name, &service);
    let (client, heard) = client(&name);
    heard.wait_connected();
    let add = || Request::AddMedia { name: "a.png".into() };
    for (request, file) in [
        (add(), None),
        (add(), Some(vec![])),
        (add(), Some(vec![0; MAX_MEDIA_BYTES + 1])),
        (Request::Info, Some(vec![1])),
        (Request::Info, Some(vec![])),
    ] {
        assert!(client.call(request, file).unwrap_err().contains("32 MB"));
    }
    let endless = Request::Identify { zone: "x".repeat(MAX_MESSAGE_BYTES) };
    assert!(client.call(endless, None).is_err());
    for baseline in [None, Some(vec![]), Some(vec![0; MAX_MESSAGE_BYTES + 1])] {
        assert!(client.call(Request::RestoreIfUnchanged(NoCueConfig::default()), baseline).is_err());
    }
    assert_eq!((service.asked(), heard.statuses().as_str()), (0, "c"));
}

#[test]
fn heads_that_lie_end_their_own_connection_before_anything_is_read() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve(&name, &service);
    let (client, heard) = client(&name);
    heard.wait_connected();
    let info = br#""info""#;
    let too_long = MAX_MESSAGE_BYTES as u32 + 1;
    let too_large = MAX_MEDIA_BYTES as u32 + 1;
    for bytes in [
        vec![0; 12],
        Raw::message(9, 6, 0, info),
        Raw::message(2, 6, 0, info),
        Raw::message(1, 0, 0, info),
        Raw::message(1, too_long, 0, info),
        Raw::message(1, u32::MAX, u32::MAX, info),
        Raw::message(1, 6, 1, br#""info"x"#),
        Raw::message(1, 6, too_large, info),
        Raw::message(1, 2, 5, b"{!12345"),
    ] {
        let mut raw = Raw::connect(&name);
        raw.send(&bytes);
        raw.wait_for_the_end();
    }
    assert_eq!(service.asked(), 0);
    assert!(client.call(Request::Info, None).is_ok());
    assert_eq!(heard.statuses(), "c");
}

#[test]
fn a_text_that_is_no_request_gets_an_answer() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve(&name, &service);
    let mut raw = Raw::connect(&name);
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    // Few bytes each, but every one of them a whole profile in memory.
    let many = format!(r#"{{"setCooling":{{"profiles":[{}{{}}]}}}}"#, "{},".repeat(100_000));
    let without = r#"{"addMedia":{"name":"a.png"}}"#;
    for text in ["{!", "null", "\u{0}", "12", r#""format""#, r#"{"info":1}"#, r#"{"getMedia":{}}"#, &deep, &many, without] {
        raw.send(&Raw::request(text));
        let Response::Error(answer) = raw.reply().unwrap() else { panic!("{text:.40} was understood") };
        assert!(answer.ends_with('.') && !answer.contains("line"), "{answer}");
    }
    raw.send(&[Raw::message(1, 2, 0, b""), vec![0xFF, 0xFE]].concat());
    assert!(matches!(raw.reply().unwrap(), Response::Error(_)));
    assert_eq!(service.asked(), 0);
    assert!(raw.works());
}

#[test]
fn nobody_hears_about_old_settings_after_the_answer_to_a_change() {
    /// Slow to tell its state, after it was asked for the settings.
    struct Slow(Arc<Service>, Gate, Gate);
    impl Handler for Slow {
        fn handle(&self, request: Request, file: Option<Vec<u8>>) -> Reply {
            self.0.handle(request, file)
        }
        fn config(&self) -> Arc<NoCueConfig> {
            self.0.config()
        }
        fn state(&self) -> Arc<SystemState> {
            self.1.open();
            self.2.pass();
            self.0.state()
        }
        fn lend(&self, _: Arc<dyn Hands>, _: KeyJobs) {}
        fn cued(&self, _: Arc<dyn Hands>, _: Vec<String>) {}
    }
    let (name, slow) = (new_name(), Arc::new(Slow(Service::new(), Gate::default(), Gate::default())));
    let _server = Server::with(&name, slow.clone(), Arc::new(Notes::default()), limits()).unwrap();
    let mut raw = Raw::connect(&name);
    slow.1.pass();
    raw.send(&Raw::request(r#"{"setGeneral":{"fahrenheit":true}}"#));
    until("the change", || slow.0.asked() == 1);
    thread::sleep(ms(50));
    slow.2.open();
    let mut order = String::new();
    while !order.ends_with("new") {
        let (kind, text, _) = wire::read_message(&mut raw.0.reader, LONG, LONG).unwrap();
        match kind {
            Kind::Reply => order += "answer ",
            Kind::Config => order += if serde_json::from_slice::<NoCueConfig>(&text).unwrap().general.fahrenheit { "new" } else { "old " },
            _ => {}
        }
    }
    assert_eq!(order, "old answer new");
}

#[test]
fn startup_sends_state_but_waits_for_the_saved_configuration() {
    let (name, service) = (new_name(), Service::new());
    service.loading.store(true, Ordering::Release);
    let _server = serve(&name, &service);
    let mut raw = Raw::connect(&name);
    let (kind, _, _) = wire::read_message(&mut raw.0.reader, LONG, LONG).unwrap();
    assert_eq!(kind, Kind::State);
    service.set(|config| config.lighting.brightness = 17);
    service.loading.store(false, Ordering::Release);
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < LONG, "saved settings never arrived");
        let (kind, text, _) = wire::read_message(&mut raw.0.reader, LONG, LONG).unwrap();
        if kind == Kind::Config {
            assert_eq!(serde_json::from_slice::<NoCueConfig>(&text).unwrap().lighting.brightness, 17);
            break;
        }
        assert_eq!(kind, Kind::State);
    }
}

#[test]
fn a_late_reply_does_not_hide_a_newer_configuration() {
    struct Racing(Arc<Service>, Gate);
    impl Handler for Racing {
        fn handle(&self, _: Request, _: Option<Vec<u8>>) -> Reply {
            let first = self.0.set(|config| config.lighting.brightness = 11);
            self.0.set(|config| config.lighting.brightness = 77);
            // Wait for the pusher to observe the second save while holding the writer lock.
            self.1.pass();
            first
        }
        fn config(&self) -> Arc<NoCueConfig> {
            let config = self.0.config();
            if config.lighting.brightness == 77 {
                self.1.open();
            }
            config
        }
        fn state(&self) -> Arc<SystemState> {
            self.0.state()
        }
        fn lend(&self, _: Arc<dyn Hands>, _: KeyJobs) {}
        fn cued(&self, _: Arc<dyn Hands>, _: Vec<String>) {}
    }
    let (name, service) = (new_name(), Arc::new(Racing(Service::new(), Gate::default())));
    let _server = Server::with(&name, service, Arc::new(Notes::default()), limits()).unwrap();
    let mut raw = Raw::connect(&name);
    raw.send(&Raw::request(r#""config""#));
    assert!(matches!(raw.reply(), Ok(Response::Config(c)) if c.lighting.brightness == 11));
    let (kind, text, _) = wire::read_message(&mut raw.0.reader, LONG, LONG).unwrap();
    assert_eq!(kind, Kind::Config);
    assert_eq!(serde_json::from_slice::<NoCueConfig>(&text).unwrap().lighting.brightness, 77);
}

#[test]
fn listeners_hear_about_a_change_with_its_answer() {
    let (name, service) = (new_name(), Service::new());
    // No news from the server after the first.
    let _server = serve_with(&name, &service, Limits { pause: 2 * LONG, ..limits() });
    let (client, heard) = client(&name);
    until("the first settings", || heard.last_config().is_some());
    client.call(Request::SetGeneral(GeneralConfig { fahrenheit: true }), None).unwrap();
    until("the new settings", || heard.last_config().is_some_and(|config| config.general.fahrenheit));
}

#[test]
fn only_the_same_version_gets_past_the_greeting() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve(&name, &service);
    let mut newer = Raw::silent(&name).unwrap();
    wire::write_greeting(&mut newer.0.writer, VERSION + 1, Instant::now() + SECOND).unwrap();
    newer.send(&Raw::request(r#""closeIcue""#));
    // It learns the version of the service, although the service has hung up by then.
    thread::sleep(ms(100));
    assert_eq!(wire::read_greeting(&mut newer.0.reader, Instant::now() + SECOND).unwrap(), VERSION);
    newer.wait_for_the_end();
    for greeting in [&b"GET / HTTP/1.1\r\n"[..], b"noCUE", b""] {
        let mut stranger = Raw::silent(&name).unwrap();
        stranger.send(greeting);
        stranger.wait_for_the_end();
    }
    assert_eq!(service.asked(), 0);
    assert!(Raw::connect(&name).works());
}

#[test]
fn clients_that_stall_or_do_not_listen_are_dropped_and_hold_up_nobody() {
    let (name, service) = (new_name(), Service::new());
    service.show(&"x".repeat(20_000));
    let _server = serve_with(&name, &service, Limits { per_process: 7, ..limits() });
    let (client, heard) = client(&name);
    heard.wait_connected();

    let mut half_a_head = Raw::connect(&name);
    half_a_head.send(&[1, 0]);
    let mut half_a_text = Raw::connect(&name);
    half_a_text.send(&Raw::message(1, 1000, 0, br#"{"identify":"#));
    let mut half_a_picture = Raw::connect(&name);
    half_a_picture.send(&Raw::message(1, 27, 10_000, br#"{"addMedia":{"name":"a.gif"}}..."#));
    let mut deaf = Raw::connect(&name);
    deaf.send(&Raw::request(r#""config""#));
    let gone = Raw::connect(&name);
    drop(gone);

    let start = Instant::now();
    while start.elapsed() < 2 * SECOND {
        let asked = Instant::now();
        assert!(client.call(Request::Info, None).is_ok());
        assert!(asked.elapsed() < SECOND, "held up by {:?}", asked.elapsed());
        thread::sleep(ms(10));
    }
    for raw in [&mut half_a_head, &mut half_a_text, &mut half_a_picture, &mut deaf] {
        raw.wait_for_the_end();
    }
    assert!(!lock(&service.asked).iter().any(|request| matches!(request, Request::AddMedia { .. } | Request::Identify { .. })));
    assert_eq!(heard.statuses(), "c");
}

#[test]
fn a_flood_of_requests_has_to_wait_for_its_turn() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve_with(&name, &service, Limits { requests: 20, ..limits() });
    let (client, heard) = client(&name);
    heard.wait_connected();
    let mut raw = Raw::connect(&name);
    let start = Instant::now();
    raw.send(&Raw::request(r#""diagnostics""#).repeat(500));
    for _ in 0..50 {
        raw.reply().unwrap();
    }
    assert!(start.elapsed() > 2 * SECOND - ms(50), "50 answers after {:?}", start.elapsed());
    let asked = Instant::now();
    assert!(client.call(Request::Info, None).is_ok() && asked.elapsed() < SECOND);
}

#[test]
fn nine_live_zones_and_ordinary_calls_fit_in_the_same_second() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve_with(&name, &service, Limits::SERVICE);
    let (client, heard) = client(&name);
    heard.wait_connected();
    let start = Instant::now();
    for _ in 0..30 {
        for zone in 0..9 {
            let request = Request::StreamZone { device_id: "hub".into(), zone: zone.to_string(), pixels: vec![Rgb::WHITE; 4] };
            assert_eq!(client.call(request, None), Ok((Response::Done, None)));
        }
        assert!(matches!(client.call(Request::Info, None), Ok((Response::Info(_), None))));
    }
    // The old shared limit stalls four times. Allow a busy build machine an extra second.
    assert!(start.elapsed() < 2 * SECOND, "300 requests took {:?}", start.elapsed());
    assert_eq!(service.asked(), 300);
    assert_eq!(Limits::SERVICE.updates, 64 * 32);
}

#[test]
fn live_updates_have_a_limit_of_their_own() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve_with(&name, &service, Limits { updates: 4, ..limits() });
    let mut raw = Raw::connect(&name);
    let update = Request::StreamZone { device_id: "hub".into(), zone: "ring".into(), pixels: vec![Rgb::BLACK] };
    let request = Raw::request(&serde_json::to_string(&update).unwrap());
    let start = Instant::now();
    raw.send(&request.repeat(4));
    for _ in 0..4 {
        assert_eq!(raw.reply().unwrap(), Response::Done);
    }
    assert!(raw.works());
    assert!(start.elapsed() < ms(900));
    raw.send(&request);
    assert_eq!(raw.reply().unwrap(), Response::Done);
    assert!(start.elapsed() >= ms(950));
}

#[test]
fn one_program_gets_three_connections_and_all_together_thirty_two() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve(&name, &service);
    let mut three = [Raw::connect(&name), Raw::connect(&name), Raw::connect(&name)];
    for _ in 0..20 {
        assert!(Raw::try_connect(&name).is_none());
    }
    assert!(three.iter_mut().all(Raw::works));
    drop(three);
    assert!(Raw::connect(&name).works());

    let name = new_name();
    let _server = serve_with(&name, &service, Limits { per_process: 100, ..Limits::SERVICE });
    let mut clients: Vec<Raw> = (0..8).map(|_| Raw::connect(&name)).collect();
    let (app, heard) = client(&name);
    heard.wait_connected();
    assert!(app.call(Request::Info, None).is_ok());
    assert!(app.call(Request::CloseIcue, None).is_ok());
    app.close();
    clients.extend((8..32).map(|_| Raw::connect(&name)));
    assert!(Raw::try_connect(&name).is_none());
    assert!(clients.iter_mut().all(Raw::works));
    clients.pop();
    assert!(Raw::connect(&name).works());
}

#[test]
fn more_connections_still_allow_only_eight_pictures_at_once() {
    let gate = Arc::new(Gate::default());
    let service = Service::new().before({
        let gate = gate.clone();
        move |request| {
            if matches!(request, Request::GetMedia { .. }) {
                gate.pass();
            }
        }
    });
    let name = new_name();
    let _server = serve_with(&name, &service, Limits { per_process: 10, ..Limits::SERVICE });
    let mut readers: Vec<_> = (0..8).map(|_| Raw::connect(&name)).collect();
    for raw in &mut readers {
        raw.send(&Raw::request(r#"{"getMedia":{"id":"missing"}}"#));
    }
    until("eight pictures", || service.asked() == 8);
    let mut upload = Raw::connect(&name);
    let request = br#"{"addMedia":{"name":"a.gif"}}"#;
    upload.send(&Raw::message(1, request.len() as u32, 1, &[&request[..], &[1]].concat()));
    assert!(Raw::connect(&name).works());
    assert_eq!(service.asked(), 9, "only Info can run alongside the eight pictures");
    gate.open();
    assert!(matches!(upload.reply(), Ok(Response::Added(_))));
}

#[test]
fn work_that_is_still_going_on_keeps_its_place_when_the_client_leaves() {
    let gate = Arc::new(Gate::default());
    let service = Service::new().before({
        let gate = gate.clone();
        move |request| {
            if *request == Request::CloseIcue {
                gate.pass()
            }
        }
    });
    let name = new_name();
    let _server = serve(&name, &service);
    for _ in 0..3 {
        Raw::connect(&name).send(&Raw::request(r#""closeIcue""#));
    }
    until("three requests", || service.asked() == 3);
    thread::sleep(ms(200));
    assert!(Raw::try_connect(&name).is_none());
    gate.open();
    assert!(Raw::connect(&name).works());
}

#[test]
fn the_name_is_never_free_however_clients_come_and_go() {
    let (name, service) = (new_name(), Service::new());
    let server = serve(&name, &service);
    let (faithful, heard) = client(&name);
    heard.wait_connected();
    let done = AtomicBool::new(false);
    let visits = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    if let Ok((ends, _)) = pipe::connect(&name) {
                        visits.fetch_add(1, Ordering::Relaxed);
                        drop(ends);
                    }
                }
            });
        }
        let start = Instant::now();
        while start.elapsed() < SECOND || visits.load(Ordering::Relaxed) < 200 {
            assert!(Listener::create(&name, true).is_err(), "the name was free");
            assert!(faithful.call(Request::Info, None).is_ok());
            assert!(start.elapsed() < LONG);
        }
        let (newcomer, heard) = client(&name);
        heard.wait_connected();
        assert!(newcomer.call(Request::Info, None).is_ok());
        done.store(true, Ordering::Relaxed);
    });
    assert_eq!(heard.statuses(), "c");
    drop(server);
    assert!(Listener::create(&name, true).is_ok());
}

#[test]
#[cfg(windows)]
fn a_name_that_is_taken_is_waited_for_and_never_shared() {
    let (name, service) = (new_name(), Service::new());
    let mut trap = Trap::set(&name);
    let notes = Arc::new(Notes::default());
    let _server = Server::with(&name, service.clone(), notes.clone(), limits()).unwrap();
    until("a line in the log", || notes.recent().contains("Another program"));
    let _caught = Raw::silent(&name).unwrap();
    assert!(trap.0.accept(&trap.1).unwrap());
    // The only instance is in use, so a second one would have to be the server's.
    assert!(pipe::connect(&name).is_err());
    drop(trap);
    assert!(Raw::connect(&name).works());
}

/// Linux gives the name back as soon as its owner is gone, even after a crash. So whoever has it is alive, and nobody waits for it.
#[test]
#[cfg(target_os = "linux")]
fn a_name_that_is_taken_is_refused_at_once_and_never_shared() {
    let (name, service) = (new_name(), Service::new());
    let first = serve(&name, &service);
    let start = || Server::with(&name, service.clone(), Arc::new(Notes::default()), limits());
    assert!(start().is_err_and(|error| error.contains("could not be set up")));
    assert!(Raw::connect(&name).works());
    drop(first);
    until("the name is free", || start().is_ok_and(|_second| Raw::connect(&name).works()));
}

#[test]
#[cfg(windows)]
fn windows_applied_exactly_the_rights_we_meant() {
    let listener = Listener::create(&new_name(), true).unwrap();
    // SAFETY-relevant order: the network is refused before anyone is let in. 0x100083 has no right to add an instance.
    assert_eq!(listener.security(), "D:P(D;;FA;;;NU)(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;OW)(A;;0x100083;;;IU)");
    assert_eq!(0x100083 & 4, 0);
}

#[test]
fn the_client_asks_who_it_is_before_it_says_a_word() {
    let name = new_name();
    let mut trap = Trap::set(&name);
    let honest = Arc::new(AtomicBool::new(false));
    let seen = honest.clone();
    let me = std::process::id();
    let client = Client::with(&name, Box::new(move |process| process == me && seen.load(Ordering::Relaxed)), times());
    let mut ends = trap.catch(&name);
    assert!(ends.reader.read(&mut [0; 64], Some(Instant::now() + LONG)).is_err());
    assert!(client.call(Request::Info, None).unwrap_err().contains("not running"));
    honest.store(true, Ordering::Relaxed);
    let start = Instant::now();
    while wire::read_greeting(&mut trap.catch(&name).reader, Instant::now() + LONG).is_err() {
        assert!(start.elapsed() < LONG);
    }
}

#[test]
#[cfg(windows)]
fn a_service_that_is_not_installed_has_no_process() {
    assert_eq!(crate::service::process_of("noCUE test, not installed"), None);
}

#[test]
fn a_dozen_pictures_in_a_row_are_no_reason_to_be_busy() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve(&name, &service);
    let (client, heard) = client(&name);
    heard.wait_connected();
    for n in 0..12u8 {
        assert!(client.call(Request::AddMedia { name: "a".into() }, Some(vec![n; 10])).is_ok());
        assert_eq!(client.call(Request::GetMedia { id: n.to_string() }, None), Ok((Response::File, Some(vec![n; 10]))));
    }
}

#[test]
fn a_loss_is_told_once_and_the_client_comes_back() {
    let (name, service) = (new_name(), Service::new());
    let (client, heard) = client(&name);
    until("no service", || heard.statuses() == "d");
    assert!(client.call(Request::Info, None).unwrap_err().contains("not running"));
    for round in 1..=3 {
        let server = serve(&name, &service);
        until("a connection", || heard.statuses() == "dc".repeat(round));
        until("the settings", || heard.last_config().is_some());
        assert!(client.call(Request::Info, None).is_ok());
        drop(server);
        until("the loss", || heard.statuses() == format!("{}d", "dc".repeat(round)));
    }
}

#[test]
fn another_version_is_told_and_looked_at_again() {
    let name = new_name();
    let mut trap = Trap::set(&name);
    let (client, heard) = client(&name);
    for _ in 0..3 {
        Trap::greet(&mut trap.catch(&name), VERSION + 1);
    }
    until("the version", || heard.statuses().ends_with('v'));
    assert!(client.call(Request::Info, None).is_err());
    drop(trap);
    let _server = serve(&name, &Service::new());
    heard.wait_connected();
    assert_eq!(heard.statuses().matches('v').count(), 1);
}

/// Each of these pairs of brackets would become a whole profile in memory, whichever kind it is.
#[test]
fn a_short_text_does_not_turn_into_a_lot_of_memory() {
    for empty in ["{}", "[]"] {
        let profiles =
            |count| wire::parse_request(format!(r#"{{"setCooling":{{"profiles":[{}]}}}}"#, vec![empty; count].join(",")).as_bytes());
        assert!(matches!(profiles(1000), Some(Request::SetCooling(cooling)) if cooling.profiles.len() == 1000), "{empty}");
        assert!(profiles(100_000).is_none(), "{empty}");
    }
}

#[test]
fn a_request_whose_answer_got_lost_is_not_sent_again() {
    let name = new_name();
    let mut trap = Trap::set(&name);
    let (client, heard) = client(&name);
    for request in [Request::CloseIcue, Request::SetGeneral(GeneralConfig { fahrenheit: true })] {
        thread::scope(|scope| {
            let call = scope.spawn(|| {
                heard.wait_connected();
                client.call(request.clone(), None)
            });
            // Whichever connection the request came through, take it and hang up.
            let mut open = Vec::new();
            loop {
                let mut ends = trap.catch(&name);
                Trap::greet(&mut ends, VERSION);
                open.push(ends);
                let seen = open.iter_mut().any(|ends| {
                    wire::read_head(&mut ends.reader, Some(ms(300)), SECOND).is_ok_and(|head| {
                        let text = wire::read_part(&mut ends.reader, head.text, Instant::now() + SECOND).unwrap();
                        assert_eq!(wire::parse_request(&text), Some(request.clone()));
                        true
                    })
                });
                if seen {
                    break;
                }
                assert!(!call.is_finished(), "the request was given up before it was sent");
            }
            drop(open);
            let error = call.join().unwrap().unwrap_err();
            assert!(error.contains("before you try again"), "{error}");
        });
        let mut ends = trap.catch(&name);
        Trap::greet(&mut ends, VERSION);
        assert!(wire::read_head(&mut ends.reader, Some(ms(300)), SECOND).is_err(), "sent twice");
        // The next request needs a connection that is still there, so the client has to know first that this one is not.
        drop(ends);
        until("the loss", || heard.statuses().ends_with('d'));
    }
}

#[test]
fn an_answer_that_does_not_come_is_given_up_together_with_its_connection() {
    let name = new_name();
    let mut trap = Trap::set(&name);
    let client = Client::with(&name, Box::new(|_| true), Times { answer: ms(300), ..times() });
    let mut ends = trap.catch(&name);
    Trap::greet(&mut ends, VERSION);
    let state = serde_json::to_vec(&SystemState::default()).unwrap();
    // News that makes no sense, and news that does: neither is an answer, and neither ends the connection.
    for text in [&b"{\"values\":{\"a\":null}}"[..], b"rubbish", &state] {
        wire::write_message(&mut ends.writer, Kind::State, text, None, Instant::now() + SECOND).unwrap();
    }
    until("the connection", || !client.call(Request::Info, None).unwrap_err().contains("not running"));
    wire::read_head(&mut ends.reader, Some(SECOND), SECOND).unwrap();
    while ends.reader.read(&mut [0; 64], Some(Instant::now() + LONG)).is_ok() {}
    // The late answer finds nobody.
    let late = serde_json::to_vec(&Response::Text("late".into())).unwrap();
    assert!(wire::write_message(&mut ends.writer, Kind::Reply, &late, None, Instant::now() + SECOND).is_err());
}

#[test]
fn a_picture_that_takes_long_does_not_hold_up_a_slider() {
    let gate = Arc::new(Gate::default());
    let service = Service::new().before({
        let gate = gate.clone();
        move |request| {
            if matches!(request, Request::AddMedia { .. }) {
                gate.pass()
            }
        }
    });
    let name = new_name();
    let _server = serve(&name, &service);
    let (client, heard) = client(&name);
    heard.wait_connected();
    thread::scope(|scope| {
        let add = scope.spawn(|| client.call(Request::AddMedia { name: "long.gif".into() }, Some(vec![1; 1000])));
        until("the picture", || service.asked() == 1);
        for brightness in 0..20 {
            let lighting = LightingConfig { brightness, ..Default::default() };
            assert!(client.call(Request::SetLighting(lighting), None).is_ok());
        }
        assert!(!add.is_finished());
        gate.open();
        assert!(matches!(add.join().unwrap(), Ok((Response::Added(_), None))));
    });
    assert_eq!(heard.statuses(), "c");
}

#[test]
fn many_threads_can_call_at_once_and_each_gets_its_own_answer() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve_with(&name, &service, Limits { requests: 10_000, ..limits() });
    let (client, heard) = client(&name);
    heard.wait_connected();
    for n in 0..8 {
        assert!(client.call(Request::AddMedia { name: format!("{n}") }, Some(vec![n; 100])).is_ok());
    }
    thread::scope(|scope| {
        for n in 0..8u8 {
            let client = &client;
            scope.spawn(move || {
                for brightness in 0..25 {
                    let brightness = n * 25 + brightness;
                    let lighting = LightingConfig { brightness, ..Default::default() };
                    let Ok((Response::Config(config), None)) = client.call(Request::SetLighting(lighting), None) else { panic!() };
                    assert_eq!(config.lighting.brightness, brightness);
                    let picture = client.call(Request::GetMedia { id: n.to_string() }, None);
                    assert_eq!(picture, Ok((Response::File, Some(vec![n; 100]))));
                }
            });
        }
    });
}

#[test]
fn a_slow_listener_misses_old_states_only_and_may_ask_the_service() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve_with(&name, &service, Limits { pause: ms(10), ..limits() });
    let client = Arc::new(Client::with(&name, Box::new(|_| true), times()));
    let (asker, heard) = (Arc::downgrade(&client), Arc::new(Heard::default()));
    let (notes, answers) = (heard.clone(), Arc::new(AtomicUsize::new(0)));
    let answered = answers.clone();
    client.listen(Box::new(move |event| {
        if let Some(client) = Weak::upgrade(&asker) {
            answered.fetch_add(usize::from(client.call(Request::Info, None).is_ok()), Ordering::Relaxed);
        }
        thread::sleep(ms(100));
        lock(&notes.0).push(event);
    }));
    heard.wait_connected();
    for n in 0..50 {
        service.show(&n.to_string());
        thread::sleep(ms(10));
    }
    until("the last state", || heard.last_profile().as_deref() == Some("49"));
    assert!(lock(&heard.0).len() < 30 && answers.load(Ordering::Relaxed) > 3);
    // Whoever comes late is told how things are.
    let late = Arc::new(Heard::default());
    let notes = late.clone();
    client.listen(Box::new(move |event| lock(&notes.0).push(event)));
    until("the greeting", || late.last_profile().as_deref() == Some("49") && late.last_config().is_some());
    assert!(matches!(lock(&late.0).first(), Some(ServiceEvent::Connected)));
}

#[test]
fn nobody_is_called_after_close() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve_with(&name, &service, Limits { pause: ms(5), ..limits() });

    // While a listener is at work, `close` waits for it.
    let client = Client::with(&name, Box::new(|_| true), times());
    let (started, count) = (Arc::new(Gate::default()), Arc::new(AtomicUsize::new(0)));
    let (start, counter) = (started.clone(), count.clone());
    client.listen(Box::new(move |_| {
        start.open();
        thread::sleep(ms(100));
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    started.pass();
    client.close();
    let after = count.load(Ordering::SeqCst);
    assert!(after > 0);
    assert!(client.call(Request::Info, None).unwrap_err().contains("closing"));
    thread::sleep(ms(200));
    assert_eq!(count.load(Ordering::SeqCst), after);

    // A listener that closes the client itself is not called again either, and waits for nothing.
    let client = Arc::new(Client::with(&name, Box::new(|_| true), times()));
    let (closer, count) = (Arc::downgrade(&client), Arc::new(AtomicUsize::new(0)));
    let counter = count.clone();
    client.listen(Box::new(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
        if let Some(client) = Weak::upgrade(&closer) {
            client.close();
        }
    }));
    until("the first event", || count.load(Ordering::SeqCst) == 1);
    thread::sleep(ms(200));
    assert_eq!(count.load(Ordering::SeqCst), 1);

    // One that comes after the end is not kept.
    let held = Arc::new(());
    let weak = Arc::downgrade(&held);
    client.close();
    client.listen(Box::new(move |_| drop(held.clone())));
    assert!(weak.upgrade().is_none());
}

#[test]
fn close_ends_a_greeting_too() {
    let name = new_name();
    let mut trap = Trap::set(&name);
    let client = Client::with(&name, Box::new(|_| true), Times { greeting: LONG, ..times() });
    let heard = Arc::new(Heard::default());
    let notes = heard.clone();
    client.listen(Box::new(move |event| lock(&notes.0).push(event)));
    let mut main = trap.catch(&name);
    Trap::greet(&mut main, VERSION);
    heard.wait_connected();
    thread::scope(|scope| {
        let call = scope.spawn(|| client.call(Request::CloseIcue, None));
        let mut second = trap.catch(&name);
        assert_eq!(wire::read_greeting(&mut second.reader, Instant::now() + LONG).unwrap(), VERSION);
        let start = Instant::now();
        client.close();
        assert!(call.join().unwrap().unwrap_err().contains("closing"));
        assert!(start.elapsed() < 2 * SECOND);
    });
}

#[test]
fn close_ends_calls_that_wait_for_an_answer() {
    let gate = Arc::new(Gate::default());
    let service = Service::new().before({
        let gate = gate.clone();
        move |_| gate.pass()
    });
    let name = new_name();
    let _server = serve(&name, &service);
    let (client, heard) = client(&name);
    heard.wait_connected();
    thread::scope(|scope| {
        let calls = [Request::Info, Request::CloseIcue].map(|request| scope.spawn(|| client.call(request, None)));
        until("both requests", || service.asked() == 2);
        let start = Instant::now();
        client.close();
        for call in calls {
            assert!(call.join().unwrap().is_err());
        }
        assert!(start.elapsed() < 2 * SECOND);
        gate.open();
    });
}

#[test]
fn a_server_ends_in_time_whatever_its_handler_does() {
    let gate = Arc::new(Gate::default());
    let service = Service::new().before({
        let gate = gate.clone();
        move |request| {
            if *request == Request::CloseIcue {
                gate.pass()
            }
        }
    });
    let name = new_name();
    let server: Box<dyn Send> = Box::new(serve(&name, &service));
    let mut stuck = Raw::connect(&name);
    stuck.send(&Raw::request(r#""closeIcue""#));
    until("the request", || service.asked() == 1);
    let start = Instant::now();
    drop(server);
    assert!(start.elapsed() < 3 * SECOND);
    stuck.wait_for_the_end();
    // The name is free although the handler still has not returned.
    let server = serve(&name, &service);
    assert!(Raw::connect(&name).works());
    gate.open();
    drop(server);
}

#[test]
fn a_wait_ends_with_its_time_or_with_the_connection() {
    let name = new_name();
    let mut trap = Trap::set(&name);
    let (mut client, process) = pipe::connect(&name).unwrap();
    assert_eq!(process, std::process::id());
    let mut server = trap.catch(&name);

    let start = Instant::now();
    let error = client.reader.read(&mut [0; 8], Some(start + ms(100))).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!((ms(90)..2 * SECOND).contains(&start.elapsed()));
    let error = client.writer.write_all(&[0; 1_000_000], Instant::now() + ms(100)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);

    // Once the time is up nothing moves any more, even if it could at once.
    let late = Instant::now();
    server.writer.write_all(b"here", late + LONG).unwrap();
    assert_eq!(client.reader.read(&mut [0; 4], Some(late)).unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(server.writer.write_all(b"late", late).unwrap_err().kind(), io::ErrorKind::TimedOut);
    let mut bytes = [0; 8];
    assert_eq!(client.reader.read(&mut bytes, Some(late + LONG)).unwrap(), 4);
    assert_eq!(&bytes[..4], b"here");

    let link = client.link.clone();
    thread::scope(|scope| {
        let reading = scope.spawn(|| client.reader.read(&mut [0; 8], None));
        let writing = scope.spawn(|| client.writer.write_all(&[0; 1_000_000], Instant::now() + LONG));
        thread::sleep(ms(100));
        link.close();
        assert_eq!(reading.join().unwrap().unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(writing.join().unwrap().unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
    });
    assert!(client.reader.read(&mut [0; 8], None).is_err());
    // The other side gets what was written before, and then the end.
    while server.reader.read(&mut [0; 65536], Some(Instant::now() + LONG)).is_ok() {}
    assert!(server.writer.write_all(&[1], Instant::now() + LONG).is_err());
}

#[test]
fn reads_that_are_cancelled_lose_nothing_and_leave_the_buffer_alone() {
    let name = new_name();
    let mut trap = Trap::set(&name);
    let (mut client, _) = pipe::connect(&name).unwrap();
    let mut server = trap.catch(&name);
    let sent: Vec<u8> = (0..400_000u32).map(|n| (n % 251) as u8).collect();
    let expected = sent.clone();
    let writing = thread::spawn(move || {
        for (n, piece) in sent.chunks(997).enumerate() {
            server.writer.write_all(piece, Instant::now() + LONG).unwrap();
            if n % 8 == 0 {
                thread::sleep(ms(1));
            }
        }
        server
    });
    let (mut received, mut cancelled) = (Vec::new(), 0);
    while received.len() < expected.len() {
        let mut buffer = [0xEE; 700];
        // Longer after every read that ended too early, so that the end comes at many different moments but not always too soon.
        match client.reader.read(&mut buffer, Some(Instant::now() + Duration::from_micros(cancelled % 1500))) {
            Ok(count) => {
                received.extend_from_slice(&buffer[..count]);
                assert!(buffer[count..].iter().all(|&byte| byte == 0xEE));
            }
            Err(error) => {
                assert_eq!(error.kind(), io::ErrorKind::TimedOut);
                cancelled += 1;
                assert_eq!(buffer, [0xEE; 700]);
            }
        }
    }
    assert!(received == expected && cancelled > 0);
    drop(writing.join().unwrap());
}

fn dial(change: KeyChange) -> KeyNews {
    KeyNews { device_id: "keyboard".into(), key: "dial.right".into(), change, usual: Some(Press::VolumeUp) }
}

/// Every single one, in order, also while the app is slow. And only for as long as the app is there.
#[test]
fn keys_reach_an_app_that_has_said_that_it_presses_them() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve(&name, &service);
    let client = Client::with(&name, Box::new(|_| true), times());
    let heard = Arc::<Mutex<Vec<ServiceEvent>>>::default();
    let slow = heard.clone();
    client.listen(Box::new(move |event| {
        if matches!(event, ServiceEvent::Key(_)) {
            thread::sleep(ms(1));
        }
        lock(&slow).push(event);
    }));
    until("the connection", || !lock(&heard).is_empty());
    assert!(lock(&service.hands).is_empty(), "nobody has offered to press anything");
    let jobs = KeyJobs::from([("keyboard".to_owned(), ["g1".to_owned()].into())]);
    until("the offer", || client.call(Request::Hands(jobs.clone()), None) == Ok((Response::Done, None)));
    let (hands, theirs) = lock(&service.hands).pop().unwrap();
    assert_eq!(theirs, jobs);
    assert!(hands.is_there());
    let changes: Vec<_> = (0..120).map(|n| [KeyChange::Down, KeyChange::Up, KeyChange::Clicked][n % 3]).collect();
    assert!(changes.iter().all(|change| hands.tell(&dial(*change))));
    let keys =
        || lock(&heard).iter().filter_map(|e| if let ServiceEvent::Key(news) = e { Some(news.clone()) } else { None }).collect::<Vec<_>>();
    until("the keys", || keys().len() == changes.len());
    assert_eq!(keys(), changes.iter().map(|change| dial(*change)).collect::<Vec<_>>());
    client.close();
    until("the end", || !hands.is_there());
    assert!(!hands.tell(&dial(KeyChange::Down)));
}

#[test]
fn what_the_programs_of_an_app_ask_for_holds_as_long_as_its_connection() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve(&name, &service);
    let (client, heard) = client(&name);
    heard.wait_connected();
    for scenes in [vec!["game".to_owned(), "night".to_owned()], vec![]] {
        assert_eq!(client.call(Request::Cued(scenes.clone()), None), Ok((Response::Done, None)));
        assert_eq!(lock(&service.cued).last().unwrap().1, scenes);
    }
    let (app, _) = lock(&service.cued).pop().unwrap();
    let scenes = vec![Cued { id: "game".into(), since: 1_735_000_000_123 }];
    assert_eq!(client.call(Request::CuedSince(scenes.clone()), None), Ok((Response::Done, None)));
    let (timed_app, timed_scenes) = lock(&service.cued_since).pop().unwrap();
    assert_eq!(timed_scenes, scenes);
    assert!(timed_app.is_there());
    assert!(app.is_there() && lock(&service.hands).is_empty() && service.asked() == 0);
    client.close();
    until("the end", || !app.is_there() && !timed_app.is_there());
}

/// A key that is down and never comes up would be worse than one that is not pressed.
#[test]
fn an_app_that_takes_no_keys_loses_its_connection() {
    let (name, service) = (new_name(), Service::new());
    let _server = serve(&name, &service);
    let gate = Arc::<Gate>::default();
    let client = Client::with(&name, Box::new(|_| true), times());
    let (events, stuck) = (Arc::<Mutex<Vec<ServiceEvent>>>::default(), gate.clone());
    let heard = events.clone();
    client.listen(Box::new(move |event| {
        let is_key = matches!(event, ServiceEvent::Key(_));
        lock(&heard).push(event);
        if is_key {
            stuck.pass();
        }
    }));
    until("the offer", || client.call(Request::Hands(KeyJobs::new()), None).is_ok());
    let (hands, _) = lock(&service.hands).pop().unwrap();
    let start = Instant::now();
    while hands.tell(&dial(KeyChange::Clicked)) {
        assert!(start.elapsed() < LONG);
    }
    assert!(!hands.is_there());
    gate.open();
    until("the news of it", || lock(&events).iter().any(|event| matches!(event, ServiceEvent::Disconnected)));
}
