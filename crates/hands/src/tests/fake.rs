// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    config::{ConfigRules, NoCueConfig},
    ipc::{Reply, Request, Response, ServiceClient, ServiceEvent},
    key::{KeyChange, KeyNews, Press},
};

use crate::{
    Hands, Job, lock,
    output::{Desktop, Session, Stroke},
    player::Event,
    scan::{Code, code},
};

pub const LONG: Duration = Duration::from_secs(4);

pub fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < LONG, "worker did not make progress");
        thread::sleep(Duration::from_millis(2));
    }
}

pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NUMBER: AtomicUsize = AtomicUsize::new(0);
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/hands");
        fs::create_dir_all(&root).unwrap();
        let n = NUMBER.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("test-{}-{n}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub fn file(&self) -> PathBuf {
        self.0.join("keys.json")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.file());
        let _ = fs::remove_dir(&self.0);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Input(Code, bool),
    Move(i16, i16),
    Volume(Press),
    Open(String),
}

pub fn down(press: Press) -> Action {
    Action::Input(code(press).unwrap(), true)
}
pub fn up(press: Press) -> Action {
    Action::Input(code(press).unwrap(), false)
}

pub struct Recorder {
    pub front: Mutex<String>,
    pub registered: Mutex<Vec<u16>>,
    pub conflict: Mutex<Option<u16>>,
    pub pending: Mutex<std::collections::VecDeque<u16>>,
    pub modified: AtomicBool,
    pub session: Mutex<Session>,
    pub elevated: AtomicBool,
    pub limit: AtomicUsize,
    pub pause_input: Mutex<Option<mpsc::Receiver<()>>>,
    pub pause_open: Mutex<Option<mpsc::Receiver<()>>>,
    pub actions: Mutex<Vec<Action>>,
    pub threads: Mutex<Vec<thread::ThreadId>>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self {
            front: Mutex::default(),
            registered: Mutex::default(),
            conflict: Mutex::default(),
            pending: Mutex::default(),
            modified: AtomicBool::default(),
            session: Mutex::new(Session::Active(2)),
            elevated: AtomicBool::new(false),
            limit: AtomicUsize::new(usize::MAX),
            pause_input: Mutex::new(None),
            pause_open: Mutex::new(None),
            actions: Mutex::new(Vec::new()),
            threads: Mutex::new(Vec::new()),
        }
    }
}

impl crate::remap::Hotkeys for Recorder {
    fn in_front(&self, program: &str) -> bool {
        *lock(&self.front) == program && !self.elevated_foreground()
    }
    fn register(&self, key: u16) -> bool {
        if *lock(&self.conflict) == Some(key) {
            return false;
        }
        lock(&self.registered).push(key);
        true
    }
    fn unregister(&self, key: u16) -> bool {
        lock(&self.registered).retain(|&k| k != key);
        true
    }
    fn next_hotkey(&self) -> Result<Option<u16>, ()> {
        thread::sleep(Duration::from_millis(2));
        Ok(lock(&self.pending).pop_front())
    }
    fn modified(&self) -> bool {
        self.modified.load(Ordering::Acquire)
    }
}

impl Desktop for Recorder {
    fn session(&self) -> Session {
        *lock(&self.session)
    }
    fn elevated_foreground(&self) -> bool {
        self.elevated.load(Ordering::Acquire)
    }
    fn input(&self, strokes: &[Stroke]) -> usize {
        lock(&self.threads).push(thread::current().id());
        let accepted = strokes.len().min(self.limit.load(Ordering::Acquire));
        lock(&self.actions).extend(strokes[..accepted].iter().map(|s| Action::Input(s.key, s.down)));
        if let Some(pause) = lock(&self.pause_input).take() {
            pause.recv_timeout(LONG).unwrap();
        }
        accepted
    }
    fn volume(&self, press: Press) {
        lock(&self.actions).push(Action::Volume(press));
    }
    fn move_mouse(&self, x: i16, y: i16) {
        lock(&self.actions).push(Action::Move(x, y));
    }
    fn open(&self, target: &str) {
        lock(&self.actions).push(Action::Open(target.into()));
        let pause = lock(&self.pause_open).take();
        if let Some(pause) = pause {
            pause.recv_timeout(LONG).unwrap();
        }
    }
}

#[derive(Default)]
pub struct Client {
    pub config: Mutex<NoCueConfig>,
    pub calls: Mutex<Vec<Request>>,
    pub pause_config: Mutex<Option<mpsc::Receiver<()>>>,
}

impl ServiceClient for Client {
    fn listen(&self, _: Box<dyn Fn(ServiceEvent) + Send + Sync>) {
        panic!("the app owns the listener")
    }
    fn close(&self) {
        panic!("the app owns the pipe")
    }
    fn call(&self, request: Request, file: Option<Vec<u8>>) -> Result<Reply, String> {
        assert_eq!(file.is_some(), matches!(request, Request::RestoreIfUnchanged(_)));
        if matches!(request, Request::Config) {
            let seen = lock(&self.config).clone();
            lock(&self.calls).push(request);
            if let Some(pause) = lock(&self.pause_config).take() {
                pause.recv_timeout(LONG).unwrap();
            }
            return Ok((Response::Config(seen), None));
        }
        lock(&self.calls).push(request.clone());
        match request {
            Request::Hands(_) => return Ok((Response::Done, None)),
            Request::Adjust(change) => change.apply(&mut lock(&self.config)),
            Request::RestoreIfUnchanged(config) => {
                let mut current = lock(&self.config);
                if file != Some(nocue_engine::Rules.to_json(&current).into_bytes()) {
                    return Err(nocue_core::ipc::RESTORE_CONFLICT.to_owned());
                }
                *current = config;
            }
            _ => panic!("unexpected request"),
        }
        Ok((Response::Config(lock(&self.config).clone()), None))
    }
}

pub struct Rig {
    pub hands: Hands,
    pub desk: Arc<Recorder>,
    pub client: Arc<Client>,
    pub folder: Folder,
}

impl Rig {
    pub fn new() -> Self {
        Self::with(Folder::new())
    }

    pub fn with(folder: Folder) -> Self {
        let client = Arc::new(Client::default());
        let desk = Arc::new(Recorder::default());
        let hands = Hands::with_desktop(client.clone(), folder.0.clone(), desk.clone()).unwrap();
        Self { hands, desk, client, folder }
    }

    pub fn connect(&self) {
        self.hands.hear(&ServiceEvent::Connected);
        self.drain();
    }
    pub fn set(&self, id: &str, job: Job) {
        self.hands.set_job("kb", id, Some(job)).unwrap();
    }
    pub fn news(&self, device: &str, key: &str, change: KeyChange, usual: Option<Press>) {
        self.hands.hear(&ServiceEvent::Key(KeyNews { device_id: device.into(), key: key.into(), change, usual }));
    }
    pub fn key(&self, key: &str, change: KeyChange) {
        self.news("kb", key, change, None);
    }
    pub fn tap(&self, usual: Press) {
        self.news("mouse", "side", KeyChange::Clicked, Some(usual));
    }
    pub fn drain(&self) {
        let (tx, rx) = mpsc::channel();
        self.hands.tx.send(Event::Heard(tx)).unwrap();
        rx.recv_timeout(LONG).unwrap();
    }
    pub fn actions(&self) -> Vec<Action> {
        self.drain();
        lock(&self.desk.actions).clone()
    }
    pub fn calls(&self, count: usize) -> Vec<Request> {
        until(|| lock(&self.client.calls).len() >= count);
        lock(&self.client.calls).clone()
    }
}
