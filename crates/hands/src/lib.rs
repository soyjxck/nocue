// SPDX-License-Identifier: GPL-3.0-or-later
//! Extra keys, dials and buttons in the signed-in user's session.
#![deny(unsafe_code)]

mod job;
#[allow(unsafe_code)]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod native;
mod output;
mod player;
mod remap;
mod scan;
mod shortcut;
mod storage;
#[cfg(test)]
mod tests;
mod work;

use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
};

use nocue_core::{
    ipc::{ServiceClient, ServiceEvent},
    state::DeviceKind,
};
use output::Desktop;
use player::Event;

pub use job::*;
pub use remap::TypingMap;
pub use scan::scan_code;
pub use shortcut::{describe_shortcut, parse_shortcut};
pub use storage::{MAX_FILE_BYTES, create_private, read_settings, replace_private};

/// For the app to show once alongside the key settings.
pub const MEDIA_NOTICE: &str =
    "Windows can block media keys while the PC is locked or an administrator's window is in front. Volume and mute still work.";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Front {
    jobs: Arc<Bindings>,
    live: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    remaps: Option<remap::Remaps>,
    devices: BTreeMap<String, DeviceKind>,
}

/// One per app. Forward events from the existing listener. This library never
/// installs another listener and never closes the app's pipe.
pub struct Hands {
    folder: PathBuf,
    desktop: Arc<dyn Desktop>,
    tx: Sender<Event>,
    front: Mutex<Front>,
    actions: Mutex<Option<Receiver<SceneAction>>>,
    // Disk writes are serialized separately. The pipe never waits for a save.
    editing: Mutex<()>,
}

impl Hands {
    /// Use %APPDATA% for the current user, never the service's data directory.
    pub fn for_user(client: Arc<dyn ServiceClient>) -> io::Result<Self> {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Windows did not give the user's settings folder."))?;
        Self::start(client, base.join("noCUE"))
    }

    /// The folder contains keys.json. Start before forwarding Connected.
    pub fn start(client: Arc<dyn ServiceClient>, folder: impl Into<PathBuf>) -> io::Result<Self> {
        Self::with_desktop(client, folder.into(), Arc::new(native::Platform))
    }

    fn with_desktop(client: Arc<dyn ServiceClient>, folder: PathBuf, desktop: Arc<dyn Desktop>) -> io::Result<Self> {
        let jobs = Arc::new(storage::read(&folder)?);
        let work = work::start(client, desktop.clone())?;
        let (tx, rx) = mpsc::channel();
        let (notify, actions) = mpsc::channel();
        let ready = jobs.clone();
        let output = desktop.clone();
        let worker = thread::Builder::new().name("extra keys".into()).spawn(move || {
            player::run(rx, work, output, ready, notify);
        })?;
        let front = Front { jobs, live: Arc::new(AtomicBool::new(false)), worker: Some(worker), remaps: None, devices: BTreeMap::new() };
        Ok(Self { folder, desktop, tx, front: Mutex::new(front), actions: Mutex::new(Some(actions)), editing: Mutex::new(()) })
    }

    /// No calls into Windows, disk or the pipe on the caller's thread.
    pub fn hear(&self, event: &ServiceEvent) {
        match event {
            ServiceEvent::Connected | ServiceEvent::Disconnected | ServiceEvent::VersionMismatch => {
                let mut front = lock(&self.front);
                if front.worker.is_none() {
                    return;
                }
                // Cancel before queuing the boundary, including any macro or
                // pending side effect that has not reached the front of its queue.
                front.live.store(false, Ordering::Release);
                front.devices.clear();
                if let Some(remaps) = &front.remaps {
                    remaps.stop();
                }
                front.live = Arc::new(AtomicBool::new(matches!(event, ServiceEvent::Connected)));
                let _ = self.tx.send(Event::Connection(front.live.clone()));
            }
            ServiceEvent::Key(news) => {
                let front = lock(&self.front);
                if front.live.load(Ordering::Acquire) {
                    let _ = self.tx.send(Event::Key(news.clone()));
                }
            }
            ServiceEvent::State(state) => {
                let mut front = lock(&self.front);
                if !front.live.load(Ordering::Acquire) {
                    return;
                }
                let next: BTreeMap<_, _> = state.devices.iter().filter(|d| d.connected).map(|d| (d.id.clone(), d.kind)).collect();
                if front.devices == next {
                    return;
                }
                for id in front.devices.keys().filter(|id| !next.contains_key(*id)) {
                    let _ = self.tx.send(Event::DeviceGone(id.clone()));
                }
                front.devices = next;
                if let Some(remaps) = &front.remaps
                    && front.devices.get(&remaps.owner) != Some(&DeviceKind::Keyboard)
                {
                    remaps.stop();
                }
            }
            _ => {}
        }
    }

    /// Optional immediate notification on a Windows lock or session change.
    /// The worker also checks the session independently while a key is down.
    pub fn session_changed(&self) {
        if let Some(remaps) = &lock(&self.front).remaps {
            remaps.stop();
        }
        let _ = self.tx.send(Event::Release);
    }

    /// One temporary Windows map across keyboards. The chosen device must
    /// remain connected. Never enabled from a file, backup, scene or service.
    /// Call on the settings worker as the old thread must release its hotkeys.
    pub fn set_typing_map(&self, keyboard: &str, map: Option<TypingMap>) -> Result<(), &'static str> {
        let _editing = lock(&self.editing);
        let (old, live) = {
            let mut front = lock(&self.front);
            (front.remaps.take(), front.live.clone())
        };
        if let Some(old) = old {
            old.finish();
        }
        if let Some(map) = map {
            let mut front = lock(&self.front);
            if front.devices.get(keyboard) != Some(&DeviceKind::Keyboard) || !live.load(Ordering::Acquire) || front.worker.is_none() {
                return Err("Reconnect the keyboard first.");
            }
            front.remaps = Some(remap::Remaps::start(keyboard.into(), map, self.desktop.clone())?);
        }
        Ok(())
    }

    pub fn typing_map(&self) -> Result<Option<TypingMap>, &'static str> {
        let front = lock(&self.front);
        let Some(remaps) = &front.remaps else { return Ok(None) };
        Ok(remaps.status()?.then(|| remaps.map.clone()))
    }

    /// Cancel even a long pause, without releasing independent shortcuts.
    pub fn stop_macros(&self) {
        let _ = self.tx.send(Event::StopMacros);
    }

    /// Take once and dispatch in order in the app. Held scenes also send
    /// their release when a connection goes away or this worker ends.
    pub fn take_scene_actions(&self) -> Option<Receiver<SceneAction>> {
        lock(&self.actions).take()
    }

    /// All currently active scene ids, with the top scene last. No disk writes.
    pub fn set_scenes(&self, active: &[String]) {
        let _ = self.tx.send(Event::Scenes(active.to_vec()));
    }

    pub fn jobs(&self) -> Arc<Bindings> {
        lock(&self.front).jobs.clone()
    }

    /// Saves before publishing the new jobs. Call from the app's settings worker.
    /// None restores the key's usual function. Some(Job::Nothing) suppresses it.
    pub fn set_job(&self, device_id: &str, key_id: &str, job: Option<Job>) -> Result<(), String> {
        self.set(None, device_id, key_id, job)
    }

    /// None inherits the next lower layer. Job::Usual explicitly restores the
    /// original key, even when the base job is a remapping.
    pub fn set_scene_job(&self, scene: &str, device_id: &str, key_id: &str, job: Option<Job>) -> Result<(), String> {
        if !valid_id(scene) {
            return Err("Choose a scene.".into());
        }
        self.set(Some(scene), device_id, key_id, job)
    }

    fn set(&self, scene: Option<&str>, device_id: &str, key_id: &str, job: Option<Job>) -> Result<(), String> {
        if !valid_id(device_id) || !valid_id(key_id) {
            return Err("Choose a device and key.".into());
        }
        if let Some(job) = &job {
            job.validate()?;
        }
        let _editing = lock(&self.editing);
        let mut next = self.jobs();
        let layer = match scene {
            Some(id) => next.scenes.get(id),
            None => Some(&next.usual),
        };
        if layer.and_then(|map| map.get(device_id)).and_then(|keys| keys.get(key_id)) == job.as_ref() {
            return Ok(());
        }
        let bindings = Arc::make_mut(&mut next);
        let jobs = match scene {
            Some(id) => bindings.scenes.entry(id.into()).or_default(),
            None => &mut bindings.usual,
        };
        if let Some(job) = job {
            jobs.entry(device_id.into()).or_default().insert(key_id.into(), job);
        } else if let Some(keys) = jobs.get_mut(device_id) {
            keys.remove(key_id);
            if keys.is_empty() {
                jobs.remove(device_id);
            }
        }
        if jobs.is_empty()
            && let Some(id) = scene
        {
            bindings.scenes.remove(id);
        }
        self.publish(next)
    }

    /// Explicit cleanup only. Pass every existing scene, including inactive ones.
    pub fn retain_scenes(&self, existing: &[String]) -> Result<(), String> {
        let _editing = lock(&self.editing);
        let mut next = self.jobs();
        if next.scenes.keys().all(|id| existing.contains(id)) {
            return Ok(());
        }
        Arc::make_mut(&mut next).scenes.retain(|id, _| existing.contains(id));
        self.publish(next)
    }

    /// All of them at once, for example out of a backup. If one of them cannot be used, everything stays as it was.
    pub fn replace(&self, jobs: Bindings) -> Result<(), String> {
        self.replace_if_unchanged(None, jobs)
    }

    /// A backup restore and its rollback must both leave a newer edit alone.
    pub fn replace_if_unchanged(&self, expected: Option<&Bindings>, mut jobs: Bindings) -> Result<(), String> {
        jobs.usual.retain(|_, keys| !keys.is_empty());
        jobs.scenes.retain(|_, layer| {
            layer.retain(|_, keys| !keys.is_empty());
            !layer.is_empty()
        });
        if !jobs.scenes.keys().all(|id| valid_id(id)) {
            return Err("Choose a scene.".into());
        }
        for (device, keys) in jobs.scenes.values().chain([&jobs.usual]).flatten() {
            if !valid_id(device) || !keys.keys().all(|id| valid_id(id)) {
                return Err("Choose a device and key.".into());
            }
            keys.values().try_for_each(Job::validate)?;
        }
        let _editing = lock(&self.editing);
        let current = self.jobs();
        if expected.is_some_and(|value| *current != *value) {
            return Err("Key assignments changed. Open the backup again to review your settings.".into());
        }
        if *current == jobs {
            return Ok(());
        }
        self.publish(Arc::new(jobs))
    }

    fn publish(&self, next: Arc<Bindings>) -> Result<(), String> {
        storage::write(&self.folder, &next).map_err(|e| match e.kind() {
            io::ErrorKind::InvalidInput => "The assignments exceed 512 jobs or 1 MiB.",
            _ => "The key assignments could not be saved. Check the settings folder.",
        })?;
        let mut front = lock(&self.front);
        front.jobs = next.clone();
        let _ = self.tx.send(Event::Changed(next));
        Ok(())
    }

    /// Wait only for the input worker to release its keys. A service call or
    /// Explorer action already in progress may still be returning.
    pub fn close(&self) {
        let (worker, remaps) = {
            let mut front = lock(&self.front);
            front.live.store(false, Ordering::Release);
            let _ = self.tx.send(Event::Quit);
            (front.worker.take(), front.remaps.take())
        };
        if let Some(remaps) = remaps {
            remaps.finish();
        }
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }
}

impl Drop for Hands {
    fn drop(&mut self) {
        self.close()
    }
}
