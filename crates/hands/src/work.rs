// SPDX-License-Identifier: GPL-3.0-or-later
//! Neither a slow pipe reply nor Explorer is allowed to delay a key release.
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use nocue_core::{
    ipc::{Request, Response, ServiceClient},
    key::KeyJobs,
};

use crate::output::{Desktop, Session};

/// A key that sticks, or a device that lies, must not start a hundred programs one after the other. Whatever does not fit in here is dropped.
const WAITING: usize = 3;
/// The same one is not opened again before that.
const AGAIN: Duration = Duration::from_secs(1);

pub(crate) enum Task {
    Offer(KeyJobs),
    Profile(String),
    Lights(bool),
}

pub(crate) struct Work {
    service: Sender<Message<Task>>,
    explorer: SyncSender<Message<String>>,
    /// What has been passed on to be opened within the last moment.
    opened: Vec<(String, Instant)>,
}

struct Message<T> {
    live: Arc<AtomicBool>,
    session: Session,
    task: T,
}

impl Work {
    pub fn send(&self, live: &Arc<AtomicBool>, session: Session, task: Task) {
        let _ = self.service.send(Message { live: live.clone(), session, task });
    }

    /// Decided here and not when its turn comes, so that one key does not take the places of the others.
    pub fn open(&mut self, live: &Arc<AtomicBool>, session: Session, target: String) {
        self.opened.retain(|(_, at)| at.elapsed() < AGAIN);
        if self.opened.iter().any(|(other, _)| *other == target) {
            return;
        }
        if self.explorer.try_send(Message { live: live.clone(), session, task: target.clone() }).is_ok() {
            self.opened.push((target, Instant::now()));
        }
    }
}

pub(crate) fn start(client: Arc<dyn ServiceClient>, desktop: Arc<dyn Desktop>) -> io::Result<Work> {
    let (service, calls) = mpsc::channel::<Message<Task>>();
    let (explorer, launches) = mpsc::sync_channel::<Message<String>>(WAITING);
    let desk = desktop.clone();
    thread::Builder::new().name("key settings".into()).spawn(move || {
        for Message { live, session, task } in calls {
            if !live.load(Ordering::Acquire) {
                continue;
            }
            if let Task::Offer(ids) = task {
                let _ = client.call(Request::Hands(ids), None);
                continue;
            }
            // Read the latest settings just before the change so a key does
            // not restore an old brightness, curve or set of user profiles.
            if desk.session() != session {
                continue;
            }
            let Ok((Response::Config(config), _)) = client.call(Request::Config, None) else { continue };
            let change = match task {
                Task::Profile(id) => {
                    let mut cooling = config.cooling;
                    if cooling.active_profile_id == id {
                        continue;
                    }
                    // A user may have deleted the profile since binding the key.
                    if !matches!(id.as_str(), "quiet" | "balanced" | "performance" | "max") && !cooling.profiles.iter().any(|p| p.id == id)
                    {
                        continue;
                    }
                    cooling.active_profile_id = id;
                    Request::SetCooling(cooling)
                }
                Task::Lights(enabled) => {
                    let mut lighting = config.lighting;
                    if lighting.enabled == enabled {
                        continue;
                    }
                    lighting.enabled = enabled;
                    Request::SetLighting(lighting)
                }
                _ => continue,
            };
            if live.load(Ordering::Acquire) && desk.session() == session {
                let _ = client.call(change, None);
            }
        }
    })?;
    thread::Builder::new().name("key shortcuts".into()).spawn(move || {
        for Message { live, session, task } in launches {
            if live.load(Ordering::Acquire) && desktop.session() == session {
                desktop.open(&task);
            }
        }
    })?;
    Ok(Work { service, explorer, opened: Vec::new() })
}
