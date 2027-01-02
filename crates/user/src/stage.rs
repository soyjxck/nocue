// SPDX-License-Identifier: GPL-3.0-or-later
//! Which scenes are on. The service works that out as well, but its word comes only once a second, and in a game keys have to change at once.
//!
//! Knows neither threads nor Windows: it is told what has happened, and says what is to be done about it.
use std::time::{Duration, Instant};

use nocue_core::{
    config::NoCueConfig,
    ipc::Request,
    scene::{Chosen, Cue, Cued, Moment, Scene, Signals},
    state::SystemState,
};

use crate::cues;

/// To be carried out in this order.
#[derive(Debug, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "there are only ever a few, and not for long")]
pub(crate) enum Order {
    /// Watch for these cues from now on, and for no others.
    Watch(Vec<Cue>),
    /// Send this to the service, and tell `answered` or `refused` how that went.
    Ask(Request),
    /// The scenes that are on for the keys, the one on top last.
    Keys(Vec<String>),
}

/// The clock on the wall, and one that never jumps.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Now {
    pub wall: Moment,
    pub at: Instant,
}

/// The service may see it differently for this long, because its word is always a little late. After that it is right.
const PATIENCE: Duration = Duration::from_millis(2500);
/// After a choice that was made here, settings with an earlier one are only late. After this long they are not.
const CHOICE_SETTLES: Duration = Duration::from_secs(5);
/// After a refusal.
const ASK_AGAIN: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct Stage {
    /// Only the scene that the user has chosen, and of all scenes only their ids and cues.
    config: NoCueConfig,
    /// The choice as the service knows it.
    told: Chosen,
    chosen_here: Option<Instant>,
    /// Those that it has not answered yet.
    choices: usize,
    is_watching: bool,
    /// The watch has had its first look, so `met` is all there is.
    has_looked: bool,
    met: Vec<Cue>,
    signals: Signals,
    /// By keys that are down.
    held: Vec<String>,
    /// Everything that is up because of those two, in the order of the list.
    cued: Vec<Cued>,
    // On the first look, the service may know when an untimed cue began.
    unknown: Vec<String>,

    is_connected: bool,
    /// What the service knows of `cued`. `None` when nobody can say.
    asked: Option<Vec<String>>,
    /// How often that has been said without an answer yet.
    open: usize,
    ask_again: Option<Instant>,

    /// Worked out here.
    ours: Vec<String>,
    /// The service has said something else since then.
    differs: Option<Instant>,
    /// And for long enough: this.
    theirs: Option<Vec<String>>,
    /// What the keys go by.
    on: Vec<String>,
}

impl Stage {
    pub fn connected(&mut self, now: Now) -> Vec<Order> {
        self.disconnected();
        self.is_connected = true;
        self.settle(now)
    }

    /// The keys rest until there is a service again. Whatever it has not answered yet, its settings will tell.
    pub fn disconnected(&mut self) {
        self.is_connected = false;
        self.signals = Signals::default();
        self.config.scene.clone_from(&self.told);
        self.chosen_here = None;
        self.choices = 0;
        self.asked = None;
        self.open = 0;
        self.ask_again = None;
        self.differs = None;
        self.theirs = None;
    }

    pub fn settings(&mut self, config: &NoCueConfig, now: Now) -> Vec<Order> {
        self.told.clone_from(&config.scene);
        let is_fresh = self.chosen_here.is_some_and(|at| now.at.saturating_duration_since(at) < CHOICE_SETTLES);
        let is_late = self.choices > 0 || is_fresh && config.scene.at < self.config.scene.at;
        if !is_late {
            self.config.scene.clone_from(&config.scene);
        }
        let mut orders = Vec::new();
        let bare = |scene: &Scene| Scene {
            id: scene.id.clone(),
            cues: scene.cues.clone(),
            require_all: scene.require_all,
            profile_id: scene.profile_id.clone(),
            ..Default::default()
        };
        let is_same = |(kept, scene): (&Scene, &Scene)| {
            kept.id == scene.id && kept.cues == scene.cues && kept.require_all == scene.require_all && kept.profile_id == scene.profile_id
        };
        if self.config.scenes.len() != config.scenes.len() || !self.config.scenes.iter().zip(&config.scenes).all(is_same) {
            let before = cues::wanted(&self.config.scenes);
            self.config.scenes = config.scenes.iter().map(bare).collect();
            let wanted = cues::wanted(&self.config.scenes);
            if wanted != before {
                // What is met already stays so until the new watch has had its first look.
                self.met.retain(|cue| wanted.contains(cue));
                self.is_watching = !wanted.is_empty();
                self.has_looked &= self.is_watching;
                orders.push(Order::Watch(wanted));
            }
        }
        orders.append(&mut self.settle(now));
        orders
    }

    pub fn active(&self) -> &[String] {
        &self.on
    }

    pub fn is_connected(&self) -> bool {
        self.is_connected
    }

    /// At startup a running process may predate a saved choice. A later
    /// transition, such as returning to the foreground, begins at this look.
    pub fn met(&mut self, met: Vec<Cue>, starts: &[(Cue, u64)], now: Now) -> Vec<Order> {
        if !self.has_looked {
            for scene in &self.config.scenes {
                if !self.signals.desktop_match(scene, &met, now.wall) || self.cued.iter().any(|c| c.id == scene.id) {
                    continue;
                }
                let since = initial_time(scene, &met, starts);
                if since.is_none() {
                    self.unknown.push(scene.id.clone());
                }
                self.cued.push(Cued { id: scene.id.clone(), since: since.unwrap_or(now.wall.now) });
            }
        }
        self.met = met;
        self.has_looked = true;
        self.settle(now)
    }

    /// A key that brings up a scene for as long as it is down.
    pub fn hold(&mut self, id: String, is_down: bool, now: Now) -> Vec<Order> {
        let mut orders = Vec::new();
        self.held.retain(|held| *held != id);
        if is_down {
            // It may be up for another reason, and over because of a choice since. Then it has to end first, to begin again.
            if !self.on.contains(&id) && self.cued.iter().any(|cued| cued.id == id) {
                self.cued.retain(|cued| cued.id != id);
                self.tell(now, &mut orders);
            }
            self.held.push(id);
        }
        orders.append(&mut self.settle(now));
        orders
    }

    /// With a key. A scene that is not there any more cannot be chosen.
    pub fn choose(&mut self, id: String, now: Now) -> Vec<Order> {
        if !self.is_connected || !self.config.scenes.iter().any(|scene| scene.id == id) {
            return Vec::new();
        }
        self.config.scene = Chosen { id: Some(id.clone()), at: now.wall.now };
        self.chosen_here = Some(now.at);
        self.choices += 1;
        let mut orders = vec![Order::Ask(Request::ChooseScene(Some(id)))];
        orders.append(&mut self.settle(now));
        orders
    }

    /// The service has done it. `config`: the settings since then, if the answer holds them.
    pub fn answered(&mut self, request: &Request, config: Option<&NoCueConfig>, now: Now) -> Vec<Order> {
        self.is_answered(request);
        config.map_or_else(Vec::new, |config| self.settings(config, now))
    }

    fn is_answered(&mut self, request: &Request) {
        let open = if matches!(request, Request::ChooseScene(_)) { &mut self.choices } else { &mut self.open };
        *open = open.saturating_sub(1);
    }

    pub fn refused(&mut self, request: &Request, now: Now) -> Vec<Order> {
        self.is_answered(request);
        if let Request::ChooseScene(_) = request {
            if self.choices == 0 {
                self.config.scene.clone_from(&self.told);
                self.chosen_here = None;
            }
        } else {
            self.asked = None;
            self.ask_again = Some(now.at + ASK_AGAIN);
        }
        self.settle(now)
    }

    pub fn observe(&mut self, state: &SystemState, now: Now) -> Vec<Order> {
        self.signals.observe(&self.config.scenes, now.wall.now, &state.values, state.alerts.iter().map(|alert| alert.level).max());
        self.state(&state.scenes, now)
    }

    /// The word of the service, once a second. `on`: `SystemState::scenes`.
    pub fn state(&mut self, on: &[String], now: Now) -> Vec<Order> {
        if self.config.scenes.is_empty() && on.is_empty() && self.on.is_empty() && self.asked.as_ref().is_none_or(Vec::is_empty) {
            return Vec::new();
        }
        // It may be another time of day.
        let mut orders = self.settle(now);
        if self.open + self.choices > 0 || self.asked.is_none() {
            // It does not know yet what is known here.
            self.differs = None;
        } else if on == self.ours {
            self.differs = None;
            self.theirs = None;
        } else if self.theirs.is_some() {
            self.theirs = Some(on.to_vec());
        } else if now.at.saturating_duration_since(*self.differs.get_or_insert(now.at)) >= PATIENCE {
            // Mostly it only knows better since when a scene is up, because this app has been started again in the meantime.
            for cued in &mut self.cued {
                cued.since = if on.contains(&cued.id) { now.wall.now } else { 0 };
            }
            self.ours = self.work_out(now);
            self.differs = None;
            self.theirs = (self.ours != on).then(|| on.to_vec());
        }
        self.show(&mut orders);
        orders
    }

    fn work_out(&self, now: Now) -> Vec<String> {
        self.config.scenes_with(&self.cued, now.wall, &self.signals).into_iter().map(|scene| scene.id.clone()).collect()
    }

    /// Something may be different now.
    fn settle(&mut self, now: Now) -> Vec<Order> {
        let mut orders = Vec::new();
        let is_up = |scene: &&Scene| self.held.contains(&scene.id) || self.signals.desktop_match(scene, &self.met, now.wall);
        let since = |id: &str| self.cued.iter().find(|cued| cued.id == id).map_or(now.wall.now, |cued| cued.since.min(now.wall.now));
        let up = self.config.scenes.iter().filter(is_up).map(|scene| Cued { id: scene.id.clone(), since: since(&scene.id) });
        self.cued = up.collect();
        self.unknown.retain(|id| self.cued.iter().any(|entry| &entry.id == id));
        self.tell(now, &mut orders);
        let ours = self.work_out(now);
        if ours != self.ours {
            self.ours = ours;
            self.differs = None;
            self.theirs = None;
        }
        self.show(&mut orders);
        orders
    }

    fn tell(&mut self, now: Now, orders: &mut Vec<Order>) {
        let ids: Vec<_> = self.cued.iter().map(|cued| cued.id.clone()).collect();
        let is_known = match &self.asked {
            Some(asked) => *asked == ids,
            // The service remembers since when a scene has been up, also while this app is started again. So it has to hear that nothing is up
            // any more, but not before somebody has looked.
            None => ids.is_empty() && (self.config.scenes.is_empty() || self.is_watching && !self.has_looked),
        };
        if !self.is_connected || is_known || self.ask_again.is_some_and(|at| now.at < at) {
            return;
        }
        self.asked = Some(ids);
        self.ask_again = None;
        self.open += 1;
        let mut entries = self.cued.clone();
        for entry in &mut entries {
            if self.unknown.contains(&entry.id) {
                entry.since = u64::MAX;
            }
        }
        self.unknown.clear();
        orders.push(Order::Ask(Request::CuedSince(entries)));
    }

    fn show(&mut self, orders: &mut Vec<Order>) {
        let on = self.theirs.as_ref().unwrap_or(&self.ours);
        if *on != self.on {
            self.on.clone_from(on);
            orders.push(Order::Keys(self.on.clone()));
        }
    }
}

fn initial_time(scene: &Scene, met: &[Cue], starts: &[(Cue, u64)]) -> Option<u64> {
    let mut times = scene
        .cues
        .iter()
        .filter(|cue| met.contains(cue))
        .filter_map(|cue| starts.iter().find(|(seen, _)| seen == cue).map(|(_, start)| *start));
    if scene.require_all {
        // The last condition starts an all-of scene. Only claim a time
        // when every condition could be dated.
        let mut latest = None;
        for _ in &scene.cues {
            latest = latest.max(Some(times.next()?));
        }
        latest
    } else {
        times.min()
    }
}

#[cfg(test)]
mod tests;
