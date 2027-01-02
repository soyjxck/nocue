// SPDX-License-Identifier: GPL-3.0-or-later
pub(crate) trait Clients: Send + Sync {
    fn running(&self) -> Result<bool, String>;
    /// Look at every process again, whatever is known about it.
    fn forget(&self) {}
}

/// For a PC that has no iCUE at all.
pub(crate) struct Nobody;

impl Clients for Nobody {
    fn forget(&self) {}
    fn running(&self) -> Result<bool, String> {
        Ok(false)
    }
}

#[cfg(windows)]
mod windows {
    use super::Clients;
    use std::{
        collections::HashMap,
        path::{Component, Components, Path},
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering::SeqCst},
        },
        time::Duration,
    };

    use crate::{lock, ms, platform, time::Clock};

    /// Which processes are iCUE. Listing them costs next to nothing, but asking each for its name would be most of what noCUE does.
    #[derive(Default)]
    pub(crate) struct Cache {
        previous: HashMap<u32, bool>,
        next: HashMap<u32, bool>,
        refreshed: Option<Duration>,
    }

    impl Cache {
        /// `check` says `None` when it could not find out. Then it is asked again every time. Until it knows, such a process is not iCUE: some
        /// belong to Windows and never say who they are, and cooling cannot wait for that.
        pub fn scan(&mut self, now: Duration, ids: &[u32], mut check: impl FnMut(u32) -> Option<bool>) -> bool {
            // A process can end and another one get its number between two looks.
            let refresh = self.refreshed.is_none_or(|last| now.saturating_sub(last) >= ms(30000));
            self.next.clear();
            let mut found = false;
            for &pid in ids.iter().filter(|&&p| p != 0) {
                let known = self.previous.get(&pid).copied().filter(|_| !refresh);
                if let Some(hit) = known.or_else(|| check(pid)) {
                    found |= hit;
                    self.next.insert(pid, hit);
                }
            }
            std::mem::swap(&mut self.previous, &mut self.next);
            if refresh {
                self.refreshed = Some(now);
            }
            found
        }
    }

    pub(crate) fn is_client(image: &Path) -> bool {
        image.file_name().is_some_and(|name| name.eq_ignore_ascii_case("iCUE.exe"))
    }

    /// What follows the folder `root` in a path, if the path leads there.
    fn below<'a>(path: &'a Path, root: &Path) -> Option<Components<'a>> {
        let mut parts = path.components();
        let same = |part: Component<'_>| parts.next().is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(part.as_os_str()));
        (path.is_absolute() && root.is_absolute() && root.components().all(same)).then_some(parts)
    }

    /// Whether only administrators can put a program there.
    pub(crate) fn in_program_files(image: &Path) -> bool {
        platform::program_files().iter().any(|root| below(image, root).is_some())
    }

    fn named(pid: u32) -> Option<bool> {
        platform::Process::open(pid).and_then(|p| p.image()).map(|p| is_client(&p))
    }

    /// One look at all processes, for a program that does not stay.
    pub(crate) fn is_running() -> Result<bool, String> {
        Ok(platform::processes()?.into_iter().any(|pid| named(pid) == Some(true)))
    }

    pub(crate) struct Icue {
        clock: Clock,
        cache: Mutex<Cache>,
        refresh: AtomicBool,
    }

    impl Icue {
        pub fn new(clock: Clock) -> Self {
            Self { clock, cache: Mutex::default(), refresh: false.into() }
        }
    }

    impl Clients for Icue {
        fn running(&self) -> Result<bool, String> {
            let ids = platform::processes()?;
            let mut cache = lock(&self.cache);
            if self.refresh.swap(false, SeqCst) {
                cache.refreshed = None;
            }
            Ok(cache.scan(self.clock.now(), &ids, named))
        }

        fn forget(&self) {
            self.refresh.store(true, SeqCst);
        }
    }
}
#[cfg(windows)]
pub(crate) use windows::*;
