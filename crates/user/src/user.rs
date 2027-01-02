// SPDX-License-Identifier: GPL-3.0-or-later
//! Brings together what the service says, what the user's programs do, and which keys are pressed.
use std::{
    collections::VecDeque,
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    ipc::{Request, Response, ServiceClient, ServiceEvent},
    scene::{Cue, Moment},
    screen::WallClock,
};
use nocue_hands::{Bindings, Hands, SceneAction};

use crate::{
    lock, native,
    record::{Recorder, Recording, RecordingState},
    stage::{Now, Order, Stage},
};

/// At the first look Windows may also know when a program started.
pub(crate) type Tell = Box<dyn Fn(Vec<Cue>, &[(Cue, u64)]) + Send>;

/// What this needs from Windows. Tests have one of their own.
pub(crate) trait Desktop: Send + Sync {
    fn moment(&self) -> Moment;
    fn clock(&self) -> WallClock;

    /// The decimal sign of this user, and what stands between the entries of a list.
    fn signs(&self) -> (String, String);

    /// Says which of these cues are met, first at the beginning and then whenever that changes, until the answer is dropped. Never on the thread
    /// that has called this.
    fn watch(&self, cues: Vec<Cue>, tell: Tell) -> io::Result<Box<dyn Send>>;
}

pub(crate) struct Windows;

impl Desktop for Windows {
    fn moment(&self) -> Moment {
        native::moment()
    }

    fn clock(&self) -> WallClock {
        native::clock()
    }

    fn signs(&self) -> (String, String) {
        native::signs()
    }

    fn watch(&self, cues: Vec<Cue>, tell: Tell) -> io::Result<Box<dyn Send>> {
        native::watch(cues, tell)
    }
}

/// What this needs from `Hands`. Tests press no keys.
pub(crate) trait Keys: Send + Sync {
    fn hear(&self, event: &ServiceEvent);
    fn set_scenes(&self, on: &[String]);
    fn jobs(&self) -> Arc<Bindings>;
    fn replace_if_unchanged(&self, expected: &Bindings, jobs: Bindings) -> Result<(), String>;
    fn close(&self);
}

impl Keys for Hands {
    fn hear(&self, event: &ServiceEvent) {
        self.hear(event);
    }

    fn set_scenes(&self, on: &[String]) {
        self.set_scenes(on);
    }

    fn jobs(&self) -> Arc<Bindings> {
        self.jobs()
    }

    fn replace_if_unchanged(&self, expected: &Bindings, jobs: Bindings) -> Result<(), String> {
        self.replace_if_unchanged(Some(expected), jobs)
    }

    fn close(&self) {
        self.close();
    }
}

/// One for the app, from its start to its end. Everything that waits for something waits on a thread of its own.
///
/// While no scene has a cue and nothing is recorded, all of them sleep, and there is neither a hook nor a timer.
pub struct User {
    pub(crate) shared: Arc<Shared>,
}

pub(crate) struct Shared {
    pub client: Arc<dyn ServiceClient>,
    pub desktop: Arc<dyn Desktop>,
    pub keys: OnceLock<Arc<dyn Keys>>,
    hands: OnceLock<Arc<Hands>>,
    scenes: Mutex<Scenes>,
    /// To the thread that waits for the answers of the service, with the number of the connection that they are meant for.
    calls: Sender<(u64, Request)>,
    pub recorder: Arc<Recorder>,
}

#[derive(Default)]
struct Scenes {
    stage: Stage,
    /// Counts the connections and their ends. An answer from an earlier one says nothing about this one.
    connection: u64,
    watch: Option<Box<dyn Send>>,
    /// Counts the watches. An earlier one may have a last word, and nobody listens to it any more.
    watched: u64,
    is_closed: bool,
}

impl User {
    /// Before `ServiceClient::listen`, so that no event is missed. What the user has assigned to keys, and what they want to have recorded, is
    /// in their own folder.
    pub fn start(client: Arc<dyn ServiceClient>) -> Self {
        #[cfg(target_os = "linux")]
        let folder = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join(".config")));
        #[cfg(windows)]
        let folder = std::env::var_os("APPDATA").map(PathBuf::from).filter(|folder| folder.is_absolute());
        Self::with(client, folder.map(|folder| folder.join("noCUE")))
    }

    /// With another folder, so that a demo or a test leaves the user's own settings alone. It still presses keys and watches programs like the
    /// real one, if the service behind `client` gives it a reason to.
    pub fn start_in(client: Arc<dyn ServiceClient>, folder: PathBuf) -> Self {
        Self::with(client, Some(folder))
    }

    fn with(client: Arc<dyn ServiceClient>, folder: Option<PathBuf>) -> Self {
        let shared = Shared::start(client, Arc::new(Windows), None, None, folder.clone());
        if let Some(folder) = folder
            && !shared.start_keys(&folder)
        {
            let weak = Arc::downgrade(&shared);
            let _ = thread::Builder::new().name("noCUE key recovery".into()).spawn(move || {
                loop {
                    thread::sleep(Duration::from_secs(30));
                    if weak.upgrade().is_none_or(|shared| shared.start_keys(&folder)) {
                        break;
                    }
                }
            });
        }
        Self { shared }
    }

    /// Call this with every event, directly in the listener and not only when the window has time for it: in a game a key has to be pressed at
    /// once. It never waits for anything.
    pub fn hear(&self, event: &ServiceEvent) {
        self.shared.hear(event);
    }

    /// For the settings of keys. The error is for the user.
    pub fn hands(&self) -> Result<&Hands, &str> {
        self.shared.hands.get().map(Arc::as_ref).ok_or(KEYS_UNREADABLE)
    }

    /// What is being recorded, and how it is going.
    pub fn recording(&self) -> RecordingState {
        self.shared.recorder.state()
    }

    /// Records this from now on, in a new file, also after the next start of the app. `None` ends it. Waits for the disk.
    pub fn record(&self, recording: Option<Recording>) -> Result<(), String> {
        self.shared.recorder.set(recording)
    }

    /// Lets go of all keys and finishes the recording. Before `ServiceClient::close`. Nothing happens after that any more.
    pub fn close(&self) {
        self.shared.close();
    }
}

pub(crate) const KEYS_UNREADABLE: &str = "Your key settings could not be read. Check keys.json. noCUE will try again in 30 seconds.";

impl Drop for User {
    fn drop(&mut self) {
        self.shared.close();
    }
}

impl Shared {
    fn start_keys(self: &Arc<Self>, folder: &std::path::Path) -> bool {
        if lock(&self.scenes).is_closed || self.keys.get().is_some() {
            return true;
        }
        // Do not hold the listener or the scene lock while waiting for the file.
        let Ok(hands) = Hands::start(self.client.clone(), folder).map(Arc::new) else { return false };
        let scenes = lock(&self.scenes);
        if scenes.is_closed {
            return true;
        }
        if let Some(actions) = hands.take_scene_actions() {
            self.listen_for_keys(actions);
        }
        hands.set_scenes(scenes.stage.active());
        if scenes.stage.is_connected() {
            hands.hear(&ServiceEvent::Connected);
        }
        let _ = self.keys.set(hands.clone());
        let _ = self.hands.set(hands);
        true
    }

    fn listen_for_keys(self: &Arc<Self>, actions: Receiver<SceneAction>) {
        let weak = Arc::downgrade(self);
        let _ = thread::Builder::new().name("noCUE scene keys".into()).spawn(move || follow_keys(&weak, actions));
    }

    pub fn start(
        client: Arc<dyn ServiceClient>,
        desktop: Arc<dyn Desktop>,
        keys: Option<Arc<dyn Keys>>,
        actions: Option<Receiver<SceneAction>>,
        folder: Option<PathBuf>,
    ) -> Arc<Self> {
        let (calls, waiting) = channel();
        let recorder = Recorder::start(desktop.clone(), folder);
        let keys = keys.map(OnceLock::from).unwrap_or_default();
        let shared = Arc::new(Self { client, desktop, keys, hands: OnceLock::new(), scenes: Mutex::default(), calls, recorder });
        // Without these threads scenes still come up by the clock and by hand, only not by programs or keys.
        let weak = Arc::downgrade(&shared);
        let _ = thread::Builder::new().name("noCUE requests".into()).spawn(move || ask_service(&weak, waiting));
        if let Some(actions) = actions {
            shared.listen_for_keys(actions);
        }
        shared
    }

    pub fn hear(self: &Arc<Self>, event: &ServiceEvent) {
        let forward = || {
            if let Some(keys) = self.keys.get() {
                keys.hear(event);
            }
        };
        match event {
            ServiceEvent::Connected => self.turn(|scenes, now| {
                forward();
                scenes.connection += 1;
                scenes.stage.connected(now)
            }),
            ServiceEvent::Disconnected | ServiceEvent::VersionMismatch => {
                self.recorder.pause();
                self.turn(|scenes, _| {
                    forward();
                    scenes.connection += 1;
                    scenes.stage.disconnected();
                    Vec::new()
                });
            }
            ServiceEvent::Config(config) => {
                forward();
                self.recorder.set_fahrenheit(config.general.fahrenheit);
                self.turn(|scenes, now| scenes.stage.settings(config, now));
            }
            ServiceEvent::State(state) => {
                forward();
                self.recorder.hear(state);
                self.turn(|scenes, now| scenes.stage.observe(state, now));
            }
            ServiceEvent::Key(_) => forward(),
        }
    }

    /// Everything about scenes happens in turns, and whatever follows from one is ordered before the next begins.
    fn turn(self: &Arc<Self>, what: impl FnOnce(&mut Scenes, Now) -> Vec<Order>) {
        let mut scenes = lock(&self.scenes);
        if scenes.is_closed {
            return;
        }
        let now = Now { wall: self.desktop.moment(), at: Instant::now() };
        let mut orders = VecDeque::from(what(&mut scenes, now));
        while let Some(order) = orders.pop_front() {
            match order {
                Order::Watch(cues) => {
                    scenes.watched += 1;
                    scenes.watch = None;
                    if !cues.is_empty() {
                        let (number, shared) = (scenes.watched, Arc::downgrade(self));
                        let tell = move |met, starts: &[(Cue, u64)]| {
                            if let Some(shared) = shared.upgrade() {
                                shared.met(number, met, starts);
                            }
                        };
                        match self.desktop.watch(cues, Box::new(tell)) {
                            Ok(watch) => scenes.watch = Some(watch),
                            // Then there is nothing to be seen.
                            Err(_) => orders.extend(scenes.stage.met(Vec::new(), &[], now)),
                        }
                    }
                }
                Order::Ask(request) => _ = self.calls.send((scenes.connection, request)),
                Order::Keys(on) => {
                    if let Some(keys) = self.keys.get() {
                        keys.set_scenes(&on);
                    }
                }
            }
        }
    }

    fn met(self: &Arc<Self>, watch: u64, met: Vec<Cue>, starts: &[(Cue, u64)]) {
        self.turn(|scenes, now| if scenes.watched == watch { scenes.stage.met(met, starts, now) } else { Vec::new() });
    }

    pub fn close(&self) {
        {
            let mut scenes = lock(&self.scenes);
            scenes.is_closed = true;
            scenes.connection += 1;
            scenes.watch = None;
        }
        if let Some(keys) = self.keys.get() {
            keys.close();
        }
        self.recorder.close();
    }
}

/// The only one that waits for the service, so nobody else has to.
fn ask_service(shared: &Weak<Shared>, waiting: Receiver<(u64, Request)>) {
    for (connection, request) in waiting {
        let Some(shared) = shared.upgrade() else { return };
        let is_over = || lock(&shared.scenes).connection != connection;
        if is_over() {
            continue;
        }
        let answer = shared.client.call(request.clone(), None);
        shared.turn(|scenes, now| match answer {
            _ if scenes.connection != connection => Vec::new(),
            Ok((Response::Config(config), _)) => scenes.stage.answered(&request, Some(&config), now),
            Ok(_) => scenes.stage.answered(&request, None, now),
            Err(_) => scenes.stage.refused(&request, now),
        });
    }
}

fn follow_keys(shared: &Weak<Shared>, actions: Receiver<SceneAction>) {
    for action in actions {
        let Some(shared) = shared.upgrade() else { return };
        shared.turn(|scenes, now| match action {
            SceneAction::Choose(id) => scenes.stage.choose(id, now),
            SceneAction::Hold { id, active } => scenes.stage.hold(id, active, now),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::fake::{FakeService, Folder};

    #[test]
    fn unreadable_keys_can_be_recovered_without_restarting_or_overwriting_them() {
        let folder = Folder::new();
        let path = folder.0.join("keys.json");
        std::fs::write(&path, b"{").unwrap();
        let user = User::start_in(Arc::new(FakeService::default()), folder.0.clone());
        assert!(user.hands().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
        std::fs::write(&path, br#"{"usual":{"kb":{"g1":"nothing"}}}"#).unwrap();
        assert!(user.shared.start_keys(&folder.0));
        assert!(user.hands().unwrap().jobs().usual["kb"].contains_key("g1"));
        assert!(user.shared.keys.get().unwrap().jobs().usual["kb"].contains_key("g1"));
    }
}
