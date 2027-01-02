// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole service in a process of its own, with simulated devices, seen from where the app is: through the real pipe.
use std::{
    collections::BTreeMap,
    io::Write,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    config::{
        ChannelRule, CoolingConfig, CoolingProfile, DeviceConfig, FanGroup, LightingConfig, NoCueConfig, ScreenConfig, ScreenFace,
        channel_key,
    },
    ipc::{Request, Response, ServiceClient, ServiceEvent},
    key::{KeyChange, KeyNews, Press},
    limit::Stop,
    option::OptionValue,
    scene::{Cue, Scene},
    state::{CoolingStatus, DeviceState, SystemState},
};
use nocue_ipc::Client;
use nocue_user::{Backup, Parts, User};

#[path = "whole/recovery.rs"]
mod recovery;

const COOLER: &str = "commander-core:ABC123";
/// Nobody has tried this model.
const UNTRIED: &str = "commander-core:SECOND";
const MOUSE: &str = "mouse:FAKE";
const KEYBOARD: &str = "keyboard:FAKE";

/// What the app has heard last.
#[derive(Clone, Default)]
struct Heard {
    state: Arc<SystemState>,
    config: Arc<NoCueConfig>,
    keys: Vec<KeyNews>,
}

struct Pc {
    folder: PathBuf,
    pipe: String,
    process: Child,
    client: Client,
    heard: Arc<Mutex<Heard>>,
}

impl Pc {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!("noCUE.Fake.{}.{}", std::process::id(), COUNT.fetch_add(1, SeqCst));
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&name);
        Self::on(folder, name)
    }

    fn on(folder: PathBuf, pipe: String) -> Self {
        Self::started_by(Command::new(env!("CARGO_BIN_EXE_fake-pc")), folder, pipe)
    }

    fn started_by(mut command: Command, folder: PathBuf, pipe: String) -> Self {
        // In case a test ends without its end.
        command.arg(&folder).arg("90").env("NOCUE_PIPE", &pipe);
        let process = command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("a process");
        let client = Client::without_check(&pipe);
        let heard = Arc::<Mutex<Heard>>::default();
        let notes = heard.clone();
        client.listen(Box::new(move |event| {
            let mut heard = notes.lock().unwrap_or_else(PoisonError::into_inner);
            match event {
                ServiceEvent::State(state) => heard.state = state,
                ServiceEvent::Config(config) => heard.config = config,
                ServiceEvent::Key(news) => heard.keys.push(news),
                _ => {}
            }
        }));
        let pc = Self { folder, pipe, process, client, heard };
        pc.until("everything is there", |heard| {
            heard.state.cooling == CoolingStatus::Normal && [COOLER, UNTRIED, MOUSE, KEYBOARD].iter().all(|id| device(heard, id).is_some())
        });
        pc
    }

    /// As it is at this moment.
    fn heard(&self) -> Heard {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    #[track_caller]
    fn until(&self, what: &str, is_so: impl Fn(&Heard) -> bool) {
        let start = Instant::now();
        loop {
            let heard = self.heard();
            if is_so(&heard) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "{what}: {:#?}\n{:?}", heard.state, heard.keys);
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Something happens to the PC: `HELP` in main.rs.
    fn happens(&mut self, line: &str) {
        writeln!(self.process.stdin.as_mut().expect("it listens"), "{line}").expect("it is there");
    }

    #[track_caller]
    fn ask(&self, request: Request) -> Response {
        self.client.call(request, None).expect("no refusal").0
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        self.client.close();
        let _ = self.process.kill();
        let _ = self.process.wait();
        if !thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }
}

fn device<'a>(heard: &'a Heard, id: &str) -> Option<&'a DeviceState> {
    heard.state.devices.iter().find(|device| device.id == id)
}

fn channels(heard: &Heard, id: &str) -> usize {
    heard.state.channels.iter().filter(|channel| channel.device_id == id).count()
}

#[test]
fn a_cooler_that_nobody_has_tried_waits_for_its_owner() {
    let mut pc = Pc::new();
    assert!(device(&pc.heard(), UNTRIED).is_some_and(|cooler| cooler.needs_consent));
    assert_eq!((channels(&pc.heard(), COOLER), channels(&pc.heard(), UNTRIED)), (7, 0));
    let yes = DeviceConfig { control: Some(true), ..Default::default() };
    pc.ask(Request::SetDevice { device_id: UNTRIED.into(), config: Some(yes) });
    pc.until("both are controlled", |heard| channels(heard, UNTRIED) == 7);
    // Its pump stands still, so everything there runs at full speed, and the other one goes on.
    pc.happens("pump off");
    pc.until("the alarm", |heard| heard.state.alerts.iter().any(|alert| alert.code == "pump-stopped"));
    pc.until("full speed", |heard| {
        let is_full = |id: &str| heard.state.channels.iter().filter(|c| c.device_id == id).all(|c| c.duty == Some(100));
        is_full(COOLER) && !is_full(UNTRIED)
    });
    // A backup from another PC cannot say no for its owner, and not yes for one that is new.
    let devices: BTreeMap<_, _> = [(UNTRIED, false), ("commander-pro:X", true)]
        .map(|(id, may)| (id.to_owned(), DeviceConfig { control: Some(may), ..Default::default() }))
        .into();
    let Response::Config(config) = pc.ask(Request::Restore(NoCueConfig { devices, ..Default::default() })) else { panic!("no settings") };
    let answer = |id: &str| config.devices.get(id).and_then(|device| device.control);
    assert_eq!((answer(UNTRIED), answer("commander-pro:X")), (Some(true), None));
}

#[test]
fn a_scene_comes_and_goes_with_its_program_and_ends_with_the_app() {
    let pc = Pc::new();
    let scene = |id: &str, profile: &str| Scene {
        id: id.into(),
        name: id.into(),
        profile_id: Some(profile.into()),
        lighting: Some(LightingConfig { enabled: false, ..Default::default() }),
        cues: vec![Cue::Front(format!("{id}.exe"))],
        ..Default::default()
    };
    pc.ask(Request::SetScenes(vec![scene("game", "max"), scene("film", "quiet")]));
    let shows = |scenes: &[&str], profile: &str| {
        pc.until(profile, |heard| heard.state.scenes == scenes && heard.state.active_profile_id == profile);
    };
    shows(&[], "balanced");
    // Another connection, as the app of the same user would be after a restart.
    let app = Client::without_check(&pc.pipe);
    let cued = |scenes: &[&str]| {
        let request = Request::Cued(scenes.iter().map(|id| id.to_string()).collect());
        let start = Instant::now();
        while app.call(request.clone(), None).is_err() {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(20));
        }
    };
    cued(&["game"]);
    shows(&["game"], "max");
    pc.ask(Request::ChooseScene(Some("film".into())));
    shows(&["film"], "quiet");
    cued(&[]);
    cued(&["game"]);
    shows(&["film", "game"], "max");
    // What the user has set stays as it is.
    assert!(pc.heard().config.lighting.enabled && pc.heard().config.cooling.active_profile_id == "balanced");
    app.close();
    shows(&["film"], "quiet");
}

#[test]
fn fans_of_a_group_run_alike() {
    let pc = Pc::new();
    let rule = |fixed_percent| ChannelRule { fixed_percent, ..Default::default() };
    let own = CoolingProfile {
        id: "mine".into(),
        name: "Mine".into(),
        pump: rule(70),
        fans: rule(40),
        overrides: [(channel_key(COOLER, "5"), rule(81))].into(),
        groups: [("front".into(), rule(63))].into(),
        ..Default::default()
    };
    let fans = ["4", "5", "6"].map(|key| channel_key(COOLER, key)).into();
    pc.ask(Request::SetGroups(vec![FanGroup { id: "front".into(), name: "Front".into(), fans, ..Default::default() }]));
    pc.ask(Request::SetCooling(CoolingConfig { active_profile_id: "mine".into(), profiles: vec![own], ..Default::default() }));
    pc.until("every fan has its speed", |heard| {
        let duties = heard.state.channels.iter().filter(|channel| channel.device_id == COOLER).map(|channel| channel.duty);
        duties.eq([70, 40, 40, 40, 63, 81, 63].map(Some))
    });
    // The user takes the group apart, and its rule goes with it.
    let Response::Config(config) = pc.ask(Request::SetGroups(vec![])) else { panic!("no settings") };
    assert!(config.cooling.profiles[0].groups.is_empty());
    pc.until("they run like all others", |heard| {
        let duties = heard.state.channels.iter().filter(|channel| channel.device_id == COOLER).map(|channel| channel.duty);
        duties.eq([70, 40, 40, 40, 40, 81, 40].map(Some))
    });
}

#[test]
fn three_radiator_and_three_case_fans_follow_separate_curves_on_one_controller() {
    use nocue_core::{
        config::{CurvePoint, RuleKind},
        sensor::ids,
    };

    let mut pc = Pc::new();
    let radiator = FanGroup {
        id: "radiator".into(),
        name: "Radiator".into(),
        radiator_of: Some(COOLER.into()),
        fans: ["1", "3", "5"].map(|key| channel_key(COOLER, key)).into(),
    };
    let case = FanGroup {
        id: "case".into(),
        name: "Case".into(),
        fans: ["2", "4", "6"].map(|key| channel_key(COOLER, key)).into(),
        ..Default::default()
    };
    let curve = |sensor: &str, points: &[(f64, u8)]| ChannelRule {
        kind: RuleKind::Curve,
        sensor_id: sensor.into(),
        points: points.iter().map(|&(temperature, duty)| CurvePoint::new(temperature, duty)).collect(),
        ..Default::default()
    };
    let liquid = curve(ids::COOLANT, &[(38.0, 60), (50.0, 100)]);
    let cpu = curve(ids::CPU_TEMPERATURE, &[(52.0, 45), (62.0, 80), (90.0, 80), (95.0, 100)]);
    let profile = CoolingProfile {
        id: "mine".into(),
        name: "Mine".into(),
        pump: ChannelRule { fixed_percent: 75, ..Default::default() },
        groups: [(radiator.id.clone(), liquid), (case.id.clone(), cpu)].into(),
        ..Default::default()
    };
    pc.ask(Request::SetGroups(vec![radiator, case]));
    pc.ask(Request::SetCooling(CoolingConfig { active_profile_id: "mine".into(), profiles: vec![profile], ..Default::default() }));

    let running = |heard: &Heard, case_duty| {
        let pump = (Some(75), None);
        let radiator = (Some(60), Some(ids::COOLANT));
        let case = (Some(case_duty), Some(ids::CPU_TEMPERATURE));
        let channels = heard.state.channels.iter().filter(|c| c.device_id == COOLER);
        let by_port: BTreeMap<_, _> = channels.map(|c| (c.key.as_str(), (c.duty, c.follows.as_deref()))).collect();
        by_port == [("0", pump), ("1", radiator), ("2", case), ("3", radiator), ("4", case), ("5", radiator), ("6", case)].into()
    };
    pc.until("both groups at idle", |heard| running(heard, 45));
    // The CPU warms up much faster than the water.
    pc.happens("load 100");
    pc.until("only the case fans speed up", |heard| running(heard, 80));
    pc.happens("pump off");
    pc.until("a stopped pump overrides both curves", |heard| {
        heard.state.cooling == CoolingStatus::Critical
            && heard.state.alerts.iter().any(|alert| alert.code == "pump-stopped")
            && heard.state.channels.iter().filter(|c| c.device_id == COOLER).map(|c| c.duty).eq([Some(100); 7])
    });
}

#[test]
fn rpm_feedback_and_the_hottest_chip_share_one_controller_with_a_coolant_curve() {
    use nocue_core::{
        config::{CurvePoint, RuleKind},
        sensor::ids,
    };
    let mut pc = Pc::new();
    let curve = |sensor: &str| ChannelRule {
        kind: RuleKind::Curve,
        sensor_id: sensor.into(),
        points: vec![CurvePoint::new(35.0, 40), CurvePoint::new(70.0, 90)],
        ..Default::default()
    };
    let profile = CoolingProfile {
        id: "feedback".into(),
        name: "Feedback".into(),
        pump: ChannelRule { fixed_percent: 75, ..Default::default() },
        fans: curve(ids::COOLANT),
        overrides: [
            (channel_key(COOLER, "4"), curve(ids::CPU_GPU_TEMPERATURE)),
            (channel_key(COOLER, "5"), curve(ids::CPU_GPU_TEMPERATURE)),
            (channel_key(COOLER, "6"), ChannelRule { kind: RuleKind::Rpm, target_rpm: Some(2000), ..Default::default() }),
        ]
        .into(),
        ..Default::default()
    };
    pc.ask(Request::SetCooling(CoolingConfig { active_profile_id: profile.id.clone(), profiles: vec![profile], ..Default::default() }));
    pc.until("the fan reaches 2000 RPM with all three sensor paths active", |heard| {
        let state = &heard.state;
        let active: Vec<_> = state.channels.iter().filter(|c| c.device_id == COOLER).collect();
        active.len() == 7
            && state.cooling == CoolingStatus::Normal
            && active.iter().all(|c| match c.index {
                0 => c.duty == Some(75),
                1..=3 => c.follows.as_deref() == Some(ids::COOLANT),
                4..=5 => c.follows.as_deref() == Some(ids::CPU_GPU_TEMPERATURE),
                6 => c.rpm.is_some_and(|rpm| rpm.abs_diff(2000) <= 40) && c.follows.is_none(),
                _ => false,
            })
    });
    pc.happens("pump off");
    pc.until("pump failure overrides RPM regulation too", |heard| {
        heard.state.cooling == CoolingStatus::Critical
            && heard.state.channels.iter().filter(|c| c.device_id == COOLER).map(|c| c.duty).eq([Some(100); 7])
    });
}

#[test]
fn keys_and_settings_of_devices_reach_the_app() {
    let mut pc = Pc::new();
    assert_eq!(pc.ask(Request::Hands([(KEYBOARD.to_owned(), ["g1".to_owned()].into())].into())), Response::Done);
    let news = |key: &str, usual| KeyNews { device_id: KEYBOARD.into(), key: key.into(), change: KeyChange::Clicked, usual };
    // One that nobody has asked for never reports, and a dial always does.
    let wanted = [news("dial.right", Some(Press::VolumeUp)), news("g1", None)];
    let start = Instant::now();
    while pc.heard().keys.len() < 2 {
        assert!(start.elapsed() < Duration::from_secs(20), "{:?}", pc.heard().keys);
        for key in ["g2", "dial.right", "g1"] {
            pc.happens(&format!("click {key}"));
        }
        thread::sleep(Duration::from_millis(700));
    }
    assert_eq!(pc.heard().keys[..2], wanted);

    // The button at the mouse, and then the app.
    pc.happens("dpi 1600");
    let dpi = |heard: &Heard| heard.config.devices.get(MOUSE).and_then(|mouse| mouse.options.get("dpi")).cloned();
    pc.until("it is a setting", |heard| dpi(heard) == Some(OptionValue::Number(1600)));
    // Discovery can report the mouse before its options arrive after a reconnect.
    let shown = |heard: &Heard| device(heard, MOUSE)?.options.iter().find(|option| option.id == "dpi").map(|option| option.value.clone());
    let slow = DeviceConfig { options: [("dpi".to_owned(), OptionValue::Number(400))].into(), ..Default::default() };
    pc.ask(Request::SetDevice { device_id: MOUSE.into(), config: Some(slow) });
    pc.until("the mouse has it", |heard| shown(heard) == Some(OptionValue::Number(400)));
    pc.happens("mouse out");
    pc.until("it is gone", |heard| device(heard, MOUSE).is_none());
    pc.happens("mouse in");
    pc.until("it is back as it was", |heard| shown(heard) == Some(OptionValue::Number(400)));
    // The process ends at once, as in a crash, and the next one knows everything.
    let (folder, pipe) = (pc.folder.clone(), pc.pipe.clone());
    let _ = pc.process.kill();
    let _ = pc.process.wait();
    let next = Pc::on(folder, pipe);
    next.until("the settings are still there", |heard| shown(heard) == Some(OptionValue::Number(400)));
}

/// The part of the app that has no window, in a folder of its own and on a connection of its own.
struct App {
    client: Arc<Client>,
    user: Arc<User>,
}

impl App {
    fn of(pc: &Pc) -> Self {
        Self::observing(pc, |_| {})
    }

    fn observing(pc: &Pc, observed: impl Fn(&ServiceEvent) + Send + Sync + 'static) -> Self {
        let client = Arc::new(Client::without_check(&pc.pipe));
        let user = Arc::new(User::start_in(client.clone(), pc.folder.join("user")));
        let hearing = user.clone();
        client.listen(Box::new(move |event| {
            hearing.hear(&event);
            observed(&event);
        }));
        let start = Instant::now();
        while client.call(Request::Info, None).is_err() {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(20));
        }
        Self { client, user }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.user.close();
        self.client.close();
    }
}

#[test]
fn a_backup_brings_everything_back() {
    let pc = Pc::new();
    let settings = || {
        let Response::Config(config) = pc.ask(Request::Config) else { panic!("no settings") };
        config
    };
    // One pixel in this shade of grey.
    let picture =
        |shade: u8| [b"GIF89a\x01\0\x01\0\x80\0\0".as_slice(), &[shade; 3], b"\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;"].concat();
    let shows = |name: &str, shade| {
        let Ok((Response::Added(item), _)) = pc.client.call(Request::AddMedia { name: name.into() }, Some(picture(shade))) else {
            panic!("no picture")
        };
        ScreenConfig { face: ScreenFace::Image, media_id: Some(item.id), ..Default::default() }
    };
    let rule = |fixed_percent| ChannelRule { fixed_percent, ..Default::default() };
    let own = CoolingProfile {
        id: "mine".into(),
        name: "Mine".into(),
        pump: rule(70),
        fans: rule(40),
        groups: [("front".into(), rule(63))].into(),
        ..Default::default()
    };
    let fans = ["4", "5"].map(|key| channel_key(COOLER, key)).into();
    pc.ask(Request::Restore(NoCueConfig {
        cooling: CoolingConfig { active_profile_id: "mine".into(), profiles: vec![own], ..Default::default() },
        groups: vec![FanGroup { id: "front".into(), name: "Front".into(), fans, ..Default::default() }],
        lighting: LightingConfig { brightness: 44, ..Default::default() },
        screen: shows("Cat.gif", 200),
        devices: [(COOLER.to_owned(), DeviceConfig { name: Some("Big one".into()), ..Default::default() })].into(),
        scenes: vec![Scene {
            id: "game".into(),
            name: "Game".into(),
            profile_id: Some("mine".into()),
            screen: Some(shows("Dog.gif", 90)),
            cues: vec![Cue::Locked],
            ..Default::default()
        }],
        ..Default::default()
    }));
    let before = settings();
    let runs = |heard: &Heard| {
        let duties = heard.state.channels.iter().filter(|channel| channel.device_id == COOLER).map(|channel| channel.duty);
        duties.eq([70, 40, 40, 40, 63, 63, 40].map(Some))
    };
    pc.until("every fan has its speed", runs);

    let app = App::of(&pc);
    let (path, stop) = (pc.folder.join("All.nocue"), Stop::new());
    let saved = app.user.save_backup(&path, &stop, &mut |_, _| {}).expect("a backup");
    assert_eq!((saved.pictures, saved.problems), (2, vec![]));

    // Since then everything has changed, and the user has said yes to the cooler that nobody has tried.
    let yes = DeviceConfig { control: Some(true), ..Default::default() };
    pc.ask(Request::Restore(NoCueConfig::default()));
    pc.ask(Request::SetDevice { device_id: UNTRIED.into(), config: Some(yes.clone()) });
    for screen in [&before.screen, before.scenes[0].screen.as_ref().unwrap()] {
        pc.ask(Request::DeleteMedia { id: screen.media_id.clone().unwrap() });
    }
    pc.until("nothing is as it was", |heard| !runs(heard) && channels(heard, UNTRIED) == 7);

    let backup = Backup::open(&path, &stop).expect("a whole file");
    let contents = backup.contents();
    assert_eq!((contents.profiles, contents.groups, contents.scenes, contents.pictures, contents.devices), (1, 1, 1, 2, 1));
    let restored = app.user.restore(&backup, Parts::ALL, &stop, &mut |_, _| {}).expect("everything");
    assert_eq!((restored.pictures, restored.problems), (2, vec![]));
    let Response::Media(items) = pc.ask(Request::ListMedia) else { panic!("no library") };
    let id = |name: &str| items.iter().find(|item| item.name == name).map(|item| item.id.clone());
    let mut wanted = before.clone();
    wanted.screen.media_id = id("Cat.gif");
    wanted.scenes[0].screen.as_mut().unwrap().media_id = id("Dog.gif");
    // No file takes back what the user has said about a cooler.
    wanted.devices.insert(UNTRIED.into(), yes);
    assert!(wanted.screen.media_id.is_some() && wanted.screen.media_id != before.screen.media_id);
    assert_eq!(settings(), wanted);
    pc.until("every fan has its speed again", |heard| runs(heard) && channels(heard, UNTRIED) == 7);
}

/// A terminal that is closed says so to what runs in it. `nohup` is there for whoever does not want that to be the end.
#[test]
#[cfg(target_os = "linux")]
fn a_closed_terminal_ends_it_in_order_but_not_after_nohup() {
    let tell = |pc: &Pc, signal: &str| {
        let id = pc.process.id().to_string();
        assert!(Command::new("sh").args(["-c", "kill -$0 $1", signal, &id]).status().is_ok_and(|status| status.success()));
    };
    let ends = |pc: &mut Pc| {
        let start = Instant::now();
        let status = loop {
            if let Some(status) = pc.process.try_wait().expect("a process of this one") {
                break status;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "it goes on");
            thread::sleep(Duration::from_millis(20));
        };
        let log = std::fs::read_to_string(pc.folder.join("service.log")).expect("a log");
        assert!(
            status.success() && log.contains("Every cooler is in onboard mode now") && log.contains("Stopped noCUE."),
            "{status} {log}"
        );
    };
    for signal in ["HUP", "INT", "TERM"] {
        let mut pc = Pc::new();
        tell(&pc, signal);
        ends(&mut pc);
    }
    let mut nohup = Command::new("sh");
    nohup.args(["-c", "trap '' HUP; exec \"$0\" \"$@\"", env!("CARGO_BIN_EXE_fake-pc")]);
    let name = format!("noCUE.Fake.{}.nohup", std::process::id());
    let mut pc = Pc::started_by(nohup, PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&name), name);
    tell(&pc, "HUP");
    thread::sleep(Duration::from_secs(1));
    assert!(pc.process.try_wait().expect("a process of this one").is_none());
    tell(&pc, "TERM");
    ends(&mut pc);
}

#[test]
#[cfg_attr(target_os = "linux", ignore = "noCUE does not watch programs on Linux yet")]
fn a_program_that_runs_brings_up_its_scene_until_the_user_says_otherwise() {
    let pc = Pc::new();
    // The only one that is certainly there is this test.
    let own = std::env::current_exe().expect("a file").file_name().and_then(|name| name.to_str()).expect("a name").to_owned();
    let scene = |cue: Cue| Scene {
        id: "work".into(),
        name: "Work".into(),
        profile_id: Some("quiet".into()),
        cues: vec![cue],
        ..Default::default()
    };
    let is_on = |heard: &Heard| heard.state.scenes == ["work"] && heard.state.active_profile_id == "quiet";
    let is_over = |heard: &Heard| heard.state.scenes.is_empty() && heard.state.active_profile_id == "balanced";
    let app = App::of(&pc);
    pc.ask(Request::SetScenes(vec![scene(Cue::Running(own.clone()))]));
    pc.until("it runs", is_on);
    pc.ask(Request::ChooseScene(None));
    pc.until("the user has the last word", is_over);
    // Also when the app is started again while the program goes on. The service hears of it at once, and looks once a second.
    drop(app);
    let (seen, received) = std::sync::mpsc::channel();
    let app = App::observing(&pc, move |event| {
        if let ServiceEvent::Config(config) = event
            && config
                .scenes
                .iter()
                .flat_map(|scene| &scene.cues)
                .any(|cue| matches!(cue, Cue::Running(name) if name == "no such program.exe"))
        {
            let _ = seen.send(());
        }
    });
    thread::sleep(Duration::from_millis(2500));
    assert!(is_over(&pc.heard()));
    // Without its program it ends, and then it can begin again.
    pc.ask(Request::SetScenes(vec![scene(Cue::Running("no such program.exe".into()))]));
    // The app has a separate connection. Two updates can otherwise fall within one push interval.
    received.recv_timeout(Duration::from_secs(10)).expect("the app saw the inactive cue");
    pc.ask(Request::SetScenes(vec![scene(Cue::Running(own))]));
    pc.until("it has begun again", is_on);
    drop(app);
    pc.until("nobody is there any more", is_over);
}
