// SPDX-License-Identifier: GPL-3.0-or-later
//! Which scenes are on. The app of whoever is in front of the PC says which ones their programs ask for.
use crate::{lock, platform};
use nocue_core::{
    key::Hands,
    scene::{Cued, MAX_SCENES, Moment},
    screen::WallClock,
};
use std::{
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(test)]
mod tests;

type Wish = (Arc<dyn Hands>, Vec<Cued>);

/// What the apps ask for, one for each user who is signed in.
#[derive(Default)]
pub(crate) struct Stage(Mutex<Vec<Wish>>);

impl Stage {
    /// `now`: in milliseconds since 1970.
    pub fn ask(&self, app: Arc<dyn Hands>, scenes: Vec<String>, now: u64) {
        let scenes = scenes.into_iter().take(MAX_SCENES).map(|id| Cued { id, since: u64::MAX }).collect();
        self.ask_since(app, scenes, now);
    }

    pub fn ask_since(&self, app: Arc<dyn Hands>, mut scenes: Vec<Cued>, now: u64) {
        scenes.truncate(MAX_SCENES);
        let mut all = lock(&self.0);
        // The app can remember a start across a service restart and can see a newer instance of the same program.
        // Older clients and cues without a known start use the last observation for this session.
        let before = all.iter().position(|(old, _)| old.session() == app.session()).map(|at| all.swap_remove(at).1).unwrap_or_default();
        for cue in &mut scenes {
            if cue.since == u64::MAX {
                cue.since = before.iter().find(|previous| previous.id == cue.id).map_or(now, |previous| previous.since);
            }
            cue.since = cue.since.min(now);
        }
        all.retain(|(old, _)| old.is_there());
        all.push((app, scenes));
    }

    /// Nothing when nobody is there, or when the app has ended.
    pub fn of(&self, session: u32, now: u64) -> Vec<Cued> {
        let mut all = lock(&self.0);
        // The app sends only changes. Remember a clock rollback even when no app sends another list.
        for (_, scenes) in &mut *all {
            for cue in scenes {
                cue.since = cue.since.min(now);
            }
        }
        let app = all.iter().find(|(app, _)| app.session() == session && app.is_there());
        app.map(|(_, cued)| cued.clone()).unwrap_or_default()
    }
}

pub(crate) fn moment() -> Moment {
    let WallClock { hour, minute, second, weekday, .. } = platform::wall_clock();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64);
    Moment { now, second: (u32::from(hour) * 60 + u32::from(minute)) * 60 + u32::from(second), weekday }
}
