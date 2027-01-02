// SPDX-License-Identifier: GPL-3.0-or-later
//! A desktop, keys and folders that have nothing to do with the user's.
use std::{
    fs, io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    config::{ConfigRules, NoCueConfig},
    ipc::{MediaItem, Reply, Request, Response, ServiceClient, ServiceEvent, ServiceInfo},
    scene::{Chosen, Cue, Moment},
    screen::WallClock,
};
use nocue_engine::Rules;
use nocue_hands::{Bindings, SceneAction};

use crate::{
    lock,
    user::{Desktop, Keys, Shared},
};

/// Waits until something has happened on another thread.
pub fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < Duration::from_secs(5), "waited for: {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// A folder for one test.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NUMBER: AtomicUsize = AtomicUsize::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/user");
        fs::create_dir_all(&root).unwrap();
        let path = root.canonicalize().unwrap().join(format!("test-{}-{number}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    /// The names of everything in it, in order.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(&self.0).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct FakeDesktop {
    pub clock: Mutex<WallClock>,
    /// Milliseconds since 1970.
    pub now: AtomicU64,
    pub signs: (&'static str, &'static str),
    pub watches: Mutex<Vec<Arc<FakeWatch>>>,
    pub is_blind: AtomicBool,
}

pub struct FakeWatch {
    pub cues: Vec<Cue>,
    tell: Mutex<crate::user::Tell>,
    pub is_over: AtomicBool,
}

impl FakeWatch {
    pub fn sees(&self, cues: &[Cue]) {
        lock(&self.tell)(cues.to_vec(), &[]);
    }
}

struct Guard(Arc<FakeWatch>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.is_over.store(true, Ordering::Release);
    }
}

pub const MORNING: WallClock = WallClock { year: 2026, month: 12, day: 30, weekday: 3, hour: 9, minute: 5, second: 0, millisecond: 0 };

impl FakeDesktop {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            clock: Mutex::new(MORNING),
            now: AtomicU64::new(1_800_000_000_000),
            signs: (",", ";"),
            watches: Mutex::default(),
            is_blind: AtomicBool::new(false),
        })
    }

    /// The last watch that somebody has asked for.
    pub fn watch(&self) -> Arc<FakeWatch> {
        lock(&self.watches).last().expect("nobody watches").clone()
    }
}

impl Desktop for FakeDesktop {
    fn moment(&self) -> Moment {
        // Never twice the same, as on a real clock.
        Moment { now: self.now.fetch_add(1, Ordering::Relaxed), second: 12 * 3600, weekday: 1 }
    }

    fn clock(&self) -> WallClock {
        *lock(&self.clock)
    }

    fn signs(&self) -> (String, String) {
        (self.signs.0.into(), self.signs.1.into())
    }

    fn watch(&self, cues: Vec<Cue>, tell: crate::user::Tell) -> io::Result<Box<dyn Send>> {
        if self.is_blind.load(Ordering::Acquire) {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        let watch = Arc::new(FakeWatch { cues, tell: Mutex::new(tell), is_over: AtomicBool::new(false) });
        lock(&self.watches).push(watch.clone());
        Ok(Box::new(Guard(watch)))
    }
}

/// Notes what it is told, and presses nothing.
#[derive(Default)]
pub struct FakeKeys {
    pub heard: Mutex<Vec<String>>,
    pub jobs: Mutex<Arc<Bindings>>,
    pub is_full: AtomicBool,
}

impl FakeKeys {
    /// Everything since the last time.
    pub fn news(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.heard))
    }
}

impl Keys for FakeKeys {
    fn hear(&self, event: &ServiceEvent) {
        let name = match event {
            ServiceEvent::Connected => "connected".into(),
            ServiceEvent::Disconnected => "disconnected".into(),
            ServiceEvent::Key(news) => format!("key {}", news.key),
            _ => return,
        };
        lock(&self.heard).push(name);
    }

    fn set_scenes(&self, on: &[String]) {
        lock(&self.heard).push(format!("[{}]", on.join(" ")));
    }

    fn jobs(&self) -> Arc<Bindings> {
        lock(&self.jobs).clone()
    }

    fn replace_if_unchanged(&self, expected: &Bindings, jobs: Bindings) -> Result<(), String> {
        if self.is_full.load(Ordering::Acquire) {
            return Err("Windows could not save the key assignments.".into());
        }
        let mut current = lock(&self.jobs);
        if **current != *expected {
            return Err("Key assignments changed.".into());
        }
        *current = Arc::new(jobs);
        Ok(())
    }

    fn close(&self) {
        lock(&self.heard).push("closed".into());
    }
}

type Refusal = Box<dyn FnMut(&Request) -> Option<&'static str> + Send>;

/// Settings and a library in memory, as strict about both as the service is.
#[derive(Default)]
pub struct FakeService {
    pub config: Mutex<Arc<NoCueConfig>>,
    pub library: Mutex<Vec<(MediaItem, Vec<u8>)>>,
    pub calls: Mutex<Vec<String>>,
    /// Asked before every request: what goes wrong with it.
    pub refuses: Mutex<Option<Refusal>>,
    /// The answer to this many of the next settings gets lost, although they are taken.
    pub is_deaf: AtomicBool,
    /// Held while the service is busy.
    pub busy: Mutex<()>,
}

pub fn picture(number: u8, length: usize) -> Vec<u8> {
    (0..length).map(|at| (at as u8).wrapping_mul(31) ^ number).collect()
}

impl FakeService {
    pub fn refuse(&self, refusal: impl FnMut(&Request) -> Option<&'static str> + Send + 'static) {
        *lock(&self.refuses) = Some(Box::new(refusal));
    }

    pub fn add(&self, name: &str, content: Vec<u8>) -> MediaItem {
        // Independent libraries must not issue the same ID for two different
        // pictures. Restore treats an existing ID as the original picture.
        static NEXT_ID: AtomicU64 = AtomicU64::new(0xabc0_0000);
        let id = format!("{:032x}", NEXT_ID.fetch_add(1, Ordering::Relaxed));
        let item = MediaItem { id, name: name.into(), width: 8, height: 8, frame_count: 1, bytes: content.len() as u64 };
        lock(&self.library).push((item.clone(), content));
        item
    }

    pub fn config(&self) -> NoCueConfig {
        (**lock(&self.config)).clone()
    }

    pub fn set(&self, config: NoCueConfig) {
        *lock(&self.config) = Arc::new(Rules.normalize(config));
    }

    pub fn names(&self) -> Vec<String> {
        lock(&self.library).iter().map(|(item, _)| item.name.clone()).collect()
    }

    /// Everything since the last time.
    pub fn news(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.calls))
    }

    pub fn answer(&self, request: Request, file: Option<Vec<u8>>) -> Result<Reply, String> {
        let name = format!("{request:?}");
        lock(&self.calls).push(
            name.split(['(', ' ']).next().unwrap_or_default().to_owned()
                + &match &request {
                    Request::Cued(ids) => format!(" [{}]", ids.join(" ")),
                    Request::CuedSince(entries) => format!(" [{}]", entries.iter().map(|c| c.id.as_str()).collect::<Vec<_>>().join(" ")),
                    Request::ChooseScene(id) => format!(" {}", id.clone().unwrap_or_default()),
                    Request::AddMedia { name } => format!(" {name}"),
                    _ => String::new(),
                },
        );
        drop(lock(&self.busy));
        if let Some(refusal) = lock(&self.refuses).as_mut().and_then(|refuses| refuses(&request)) {
            return Err(refusal.into());
        }
        let mut library = lock(&self.library);
        let place = |id: &str| library.iter().position(|(item, _)| item.id == id).ok_or("This picture is not there any more.");
        let answer = match request {
            Request::Info => Response::Info(ServiceInfo { version: "1".into(), read_only: false, memory_driver_installed: false }),
            Request::Config => Response::Config(self.config()),
            Request::ListMedia => Response::Media(library.iter().map(|(item, _)| item.clone()).collect()),
            Request::GetMedia { id } => return Ok((Response::File, Some(library[place(&id)?].1.clone()))),
            Request::DeleteMedia { id } | Request::DiscardMedia { id } => {
                let place = place(&id)?;
                library.remove(place);
                Response::Done
            }
            Request::AddMedia { name } => {
                drop(library);
                assert!(!name.is_empty() && name.chars().count() <= 150 && !name.contains(['\\', '/', ':', '"', '?', '\n']), "{name}");
                Response::Added(self.add(&name, file.expect("a picture")))
            }
            Request::RestoreIfUnchanged(_) if file.as_deref() != Some(Rules.to_json(&self.config()).as_bytes()) => {
                return Err(nocue_core::ipc::RESTORE_CONFLICT.into());
            }
            Request::Restore(config) | Request::RestoreIfUnchanged(config) => {
                self.set(config);
                if self.is_deaf.swap(false, Ordering::AcqRel) {
                    return Err("The connection to the noCUE service was lost.".into());
                }
                Response::Config(self.config())
            }
            Request::ChooseScene(id) => {
                let mut config = self.config();
                config.scene = Chosen { id, at: 1_900_000_000_000 };
                self.set(config);
                Response::Config(self.config())
            }
            Request::PauseFirmware(_) | Request::ResumeFirmware(_) | Request::ClearFirmwarePause(_) => {
                Response::Error("No wired device.".into())
            }
            Request::StreamZone { .. } | Request::Cued(_) | Request::CuedSince(_) | Request::Hands(_) => Response::Done,
            other => panic!("nobody has asked for {other:?}"),
        };
        Ok((answer, None))
    }
}

impl ServiceClient for FakeService {
    fn listen(&self, _: Box<dyn Fn(ServiceEvent) + Send + Sync>) {
        panic!("the app listens, and nobody else");
    }

    fn call(&self, request: Request, file: Option<Vec<u8>>) -> Result<Reply, String> {
        self.answer(request, file)
    }

    fn close(&self) {
        panic!("the pipe belongs to the app");
    }
}

/// Everything together, without Windows, keys or a service.
pub struct Rig {
    pub desktop: Arc<FakeDesktop>,
    pub keys: Arc<FakeKeys>,
    pub service: Arc<FakeService>,
    pub shared: Arc<Shared>,
    pub actions: Sender<SceneAction>,
    pub folder: Folder,
}

impl Rig {
    pub fn new() -> Self {
        let (desktop, keys, service, folder) =
            (FakeDesktop::new(), Arc::new(FakeKeys::default()), Arc::new(FakeService::default()), Folder::new());
        let (actions, taken) = channel();
        let shared = Shared::start(service.clone(), desktop.clone(), Some(keys.clone()), Some(taken), Some(folder.0.clone()));
        Self { desktop, keys, service, shared, actions, folder }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.shared.close();
    }
}
