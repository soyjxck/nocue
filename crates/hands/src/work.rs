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
    config::ConfigRules,
    ipc::{Adjustment, Request, Response, ServiceClient},
    key::KeyJobs,
};

use crate::output::{Desktop, Session};

/// A key that sticks, or a device that lies, must not start a hundred programs one after the other. Whatever does not fit in here is dropped.
const WAITING: usize = 3;
/// The same one is not opened again before that.
const AGAIN: Duration = Duration::from_secs(1);

pub(crate) enum Task {
    Offer(KeyJobs),
    Adjust(Adjustment, Vec<String>),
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
            let Task::Adjust(change, active) = task else { continue };
            if desk.session() != session {
                continue;
            }
            let Some((request, expected)) = adjustment(&*client, change, &active) else { continue };
            if live.load(Ordering::Acquire) && desk.session() == session {
                let _ = client.call(request, expected);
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

/// Match the tray and the app: the last active scene that supplies this
/// setting wins. The service must reject a scene edit if anything changed
/// after this read, including unrelated edits to another scene.
fn adjustment(client: &dyn ServiceClient, change: Adjustment, active: &[String]) -> Option<(Request, Option<Vec<u8>>)> {
    if !active.is_empty() {
        let (Response::Config(mut config), _) = client.call(Request::Config, None).ok()? else { return None };
        if !change.valid(&config) {
            return None;
        }
        let index = active.iter().rev().find_map(|id| {
            config.scenes.iter().position(|scene| {
                scene.id == *id
                    && match &change {
                        Adjustment::Lights(_) => scene.lighting.is_some(),
                        Adjustment::Profile(_) => scene.profile_id.is_some(),
                        _ => false,
                    }
            })
        });
        if let Some(index) = index {
            let expected = nocue_engine::Rules.to_json(&config).into_bytes();
            let scene = config.scenes.get_mut(index)?;
            match change {
                Adjustment::Lights(on) => {
                    let lights = scene.lighting.as_mut()?;
                    if lights.enabled == on {
                        return None;
                    }
                    lights.enabled = on;
                }
                Adjustment::Profile(id) => {
                    if scene.profile_id.as_ref() == Some(&id) {
                        return None;
                    }
                    scene.profile_id = Some(id);
                }
                _ => return None,
            }
            return Some((Request::RestoreIfUnchanged(config), Some(expected)));
        }
    }
    Some((Request::Adjust(change), None))
}
