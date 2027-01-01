// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::store::{Log, NoLog};

use crate::{DataFolder, lock};

mod files;
mod firmware;
#[cfg(windows)]
mod folder;
#[cfg(target_os = "linux")]
mod linux;
mod log;
mod media;
mod settings;

const LONG: Duration = Duration::from_secs(15);

fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

fn until(what: &str, condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < LONG, "waited in vain: {what}");
        thread::sleep(ms(5));
    }
}

/// A folder for one test, under `artifacts`.
struct Place(PathBuf);

impl Place {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!("{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let above = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/store");
        fs::create_dir_all(&above).unwrap();
        let path = std::path::absolute(above.join(name)).unwrap();
        #[cfg(windows)]
        fs::create_dir_all(&path).unwrap();
        // noCUE refuses a folder that others can look into.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        }
        Self(path)
    }

    /// Keeps noCUE from replacing or deleting a file. Windows does that while somebody has it open. Linux never does, so there a folder takes
    /// its place. Not even root can write over that.
    #[cfg(target_os = "linux")]
    fn block(&self, name: &str) -> Blocked {
        let (path, aside) = (self.path(name), self.0.with_extension("aside"));
        let _ = fs::rename(&path, &aside);
        fs::create_dir_all(path.join("in the way")).unwrap();
        Blocked { path, aside }
    }

    fn folder(&self) -> Arc<DataFolder> {
        Arc::new(DataFolder::at(&self.0).unwrap())
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        fs::write(self.path(name), content).unwrap();
    }

    /// Names in the folder, in order.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(&self.0).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Everything is as it was once this is dropped.
#[cfg(target_os = "linux")]
struct Blocked {
    path: PathBuf,
    aside: PathBuf,
}

#[cfg(target_os = "linux")]
impl Drop for Blocked {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
        let _ = fs::rename(&self.aside, &self.path);
    }
}

fn no_log() -> Arc<dyn Log> {
    Arc::new(NoLog)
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
