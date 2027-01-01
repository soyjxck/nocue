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

type Wish = (Arc<dyn Hands>, Vec<Cued>);

/// What the apps ask for, one for each user who is signed in.
#[derive(Default)]
pub(crate) struct Stage(Mutex<Vec<Wish>>);

impl Stage {
    /// `now`: in milliseconds since 1970.
    pub fn ask(&self, app: Arc<dyn Hands>, mut scenes: Vec<String>, now: u64) {
        scenes.truncate(MAX_SCENES);
        let mut all = lock(&self.0);
        // Whatever this session has asked for without a break goes on, also after a restart of its app.
        let before = all.iter().position(|(old, _)| old.session() == app.session()).map(|at| all.swap_remove(at).1).unwrap_or_default();
        let since = |id: &String| before.iter().find(|cued| cued.id == *id).map_or(now, |cued| cued.since);
        let cued = scenes.into_iter().map(|id| Cued { since: since(&id), id }).collect();
        all.retain(|(old, _)| old.is_there());
        all.push((app, cued));
    }

    /// Nothing when nobody is there, or when the app has ended.
    pub fn of(&self, session: u32) -> Vec<Cued> {
        let all = lock(&self.0);
        let app = all.iter().find(|(app, _)| app.session() == session && app.is_there());
        app.map(|(_, cued)| cued.clone()).unwrap_or_default()
    }
}

pub(crate) fn moment() -> Moment {
    let WallClock { hour, minute, second, weekday, .. } = platform::wall_clock();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64);
    Moment { now, second: (u32::from(hour) * 60 + u32::from(minute)) * 60 + u32::from(second), weekday }
}
