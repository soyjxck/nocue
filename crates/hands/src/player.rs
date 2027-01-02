// SPDX-License-Identifier: GPL-3.0-or-later
//! A single writer for every input event. Pauses are deadlines on that writer's
//! queue. Each ready macro gets one step before we look for the next real key.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

use nocue_core::ipc::Adjustment;
use nocue_core::key::{KeyChange, KeyJobs, KeyNews, Press};

use crate::{
    Bindings, Job, Jobs, Play, SceneAction, Step,
    output::{Desktop, Held, Keyboard, Session, volume},
    work::{Task, Work},
};

const WATCH: Duration = Duration::from_millis(50);
const VOLUME_DELAY: Duration = Duration::from_millis(500);
const VOLUME_REPEAT: Duration = Duration::from_millis(100);
const BETWEEN_PASSES: Duration = Duration::from_millis(20);
const MAX_RUNNING: usize = 64;
type Source = (String, String);

pub(crate) enum Event {
    Connection(Arc<AtomicBool>),
    Changed(Arc<Bindings>),
    Scenes(Vec<String>),
    Key(KeyNews),
    DeviceGone(String),
    StopMacros,
    Release,
    Quit,
    #[cfg(test)]
    Heard(std::sync::mpsc::Sender<()>),
}

struct Macro {
    source: Source,
    play: Play,
    steps: Vec<Step>,
    next: usize,
    text_offset: usize,
    due: Instant,
    expires: Option<Instant>,
    held: Held,
}

struct Player {
    live: Arc<AtomicBool>,
    session: Session,
    keyboard: Keyboard,
    work: Work,
    bindings: Arc<Bindings>,
    jobs: Jobs,
    requested: KeyJobs,
    active: Vec<String>,
    actions: Sender<SceneAction>,
    holds: BTreeMap<Source, String>,
    until_up: BTreeSet<Source>,
    // Remember the actual downs, even if the job or 'usual' changes before Up.
    held: BTreeMap<Source, Held>,
    repeating: BTreeMap<Source, (Press, Instant)>,
    playing: VecDeque<Macro>,
}

impl Player {
    fn connected(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }

    fn offer(&self) {
        if self.connected() {
            let mut ids = self.requested.clone();
            for (device, key) in &self.until_up {
                ids.entry(device.clone()).or_default().insert(key.clone());
            }
            self.work.send(&self.live, self.session, Task::Offer(ids));
        }
    }

    fn apply(&mut self, editing: bool) {
        let (next, requested) = self.bindings.effective(&self.active);
        let changed = |source: &Source| {
            self.jobs.get(&source.0).and_then(|keys| keys.get(&source.1)) != next.get(&source.0).and_then(|keys| keys.get(&source.1))
        };
        // A repeating macro must never outlive its stop key. Cancel changed
        // macros immediately, including modifiers held across a pause.
        self.playing.retain_mut(|m| {
            if changed(&m.source) {
                self.keyboard.release_keys(&mut m.held);
                return false;
            }
            true
        });
        let affected: Vec<_> = self.held.keys().filter(|source| changed(source)).cloned().collect();
        for source in affected {
            if editing {
                self.up(&source, true);
            } else if next.get(&source.0).is_some_and(|keys| keys.contains_key(&source.1)) {
                self.until_up.remove(&source);
            } else {
                // Keep hearing this one key until the matching Up, even when
                // the scene it just turned on has a Usual override for itself.
                self.until_up.insert(source);
            }
        }
        self.jobs = next;
        self.requested = requested;
        self.offer();
    }

    fn release(&mut self) {
        self.keyboard.release_all();
        self.held.clear();
        self.repeating.clear();
        self.playing.clear();
        for id in std::mem::take(&mut self.holds).into_values().collect::<BTreeSet<_>>() {
            let _ = self.actions.send(SceneAction::Hold { id, active: false });
        }
        if !self.until_up.is_empty() {
            self.until_up.clear();
            self.offer();
        }
    }

    fn refresh(&mut self) {
        let current = self.keyboard.desktop.session();
        if self.session != current {
            self.release();
            self.session = current;
        }
        if matches!(current, Session::Active(_)) {
            self.keyboard.retry();
        }
    }

    fn up(&mut self, source: &Source, changed: bool) {
        self.repeating.remove(source);
        if let Some(mut held) = self.held.remove(source) {
            self.keyboard.release_keys(&mut held);
        }
        if let Some(id) = self.holds.remove(source)
            && !self.holds.values().any(|old| *old == id)
        {
            let _ = self.actions.send(SceneAction::Hold { id, active: false });
        }
        if self.until_up.remove(source) && !changed {
            self.offer();
        }
        self.playing.retain_mut(|m| {
            if m.source == *source && (changed || m.play == Play::WhileHeld) {
                self.keyboard.release_keys(&mut m.held);
                false
            } else {
                true
            }
        });
    }

    fn key(&mut self, news: KeyNews) {
        self.refresh();
        if self.session == Session::Away || !self.connected() {
            return;
        }
        let source = (news.device_id, news.key);
        if news.change == KeyChange::Up {
            self.up(&source, false);
            return;
        }
        let clicked = news.change == KeyChange::Clicked;
        if !clicked && self.held.contains_key(&source) {
            return;
        }
        let job = self
            .jobs
            .get(&source.0)
            .and_then(|keys| keys.get(&source.1))
            .cloned()
            .or_else(|| news.usual.map(Job::Press))
            .unwrap_or(Job::Nothing);
        if !clicked && let Job::Press(press @ (Press::VolumeUp | Press::VolumeDown)) = job {
            self.repeating.insert(source.clone(), (press, Instant::now() + VOLUME_DELAY));
        }
        if matches!(self.session, Session::Locked(_)) {
            // Only a single volume or mute action is useful on the lock screen.
            if let Job::Press(press) = job
                && volume(press)
            {
                self.keyboard.desktop.volume(press);
                if !clicked {
                    self.held.insert(source, Held::new());
                }
            }
            return;
        }
        let mut held = Held::new();
        match job {
            Job::Usual | Job::Nothing => {}
            Job::Press(key) => self.keyboard.down(&mut held, key),
            Job::Combination(keys) => {
                for key in keys {
                    self.keyboard.down(&mut held, key);
                }
            }
            Job::Text(value) => self.keyboard.text(&value),
            Job::Open(target) => self.work.open(&self.live, self.session, target),
            Job::Profile(id) => self.work.send(&self.live, self.session, Task::Adjust(Adjustment::Profile(id), self.active.clone())),
            Job::Lights(on) => self.work.send(&self.live, self.session, Task::Adjust(Adjustment::Lights(on), self.active.clone())),
            Job::Scene(id) => {
                let _ = self.actions.send(SceneAction::Choose(id));
            }
            Job::CycleScenes(ids) => {
                let current = self.active.iter().rev().find_map(|id| ids.iter().position(|s| s == id));
                if let Some(next) = current.and_then(|i| ids.get(i + 1)).or_else(|| ids.first()) {
                    let _ = self.actions.send(SceneAction::Choose(next.clone()));
                }
            }
            Job::HoldScene(id) => {
                if !self.holds.values().any(|old| *old == id) {
                    let _ = self.actions.send(SceneAction::Hold { id: id.clone(), active: true });
                    if clicked {
                        let _ = self.actions.send(SceneAction::Hold { id: id.clone(), active: false });
                    }
                }
                if !clicked {
                    self.holds.insert(source.clone(), id);
                }
            }
            Job::Macro { steps, play } => {
                let play = if clicked && play == Play::WhileHeld { Play::Once } else { play };
                // A second press must also be able to stop counted mouse
                // motion, even when it is hard to reach the on-screen stop.
                if matches!(play, Play::UntilPressedAgain | Play::Repeat(_)) && self.playing.iter().any(|m| m.source == source) {
                    self.up(&source, true);
                } else if self.playing.len() < MAX_RUNNING {
                    self.playing.push_back(Macro {
                        source: source.clone(),
                        play,
                        steps,
                        next: 0,
                        text_offset: 0,
                        due: Instant::now(),
                        expires: matches!(play, Play::WhileHeld | Play::UntilPressedAgain)
                            .then(|| Instant::now() + Duration::from_secs(300)),
                        held: Held::new(),
                    });
                }
            }
        }
        if clicked {
            self.keyboard.release_keys(&mut held);
        } else {
            self.held.insert(source, held);
        }
    }

    fn wait(&self) -> Option<Duration> {
        if self.held.is_empty() && self.playing.is_empty() && !self.keyboard.waiting() {
            return None;
        }
        let now = Instant::now();
        Some(self.playing.iter().map(|m| m.due.saturating_duration_since(now)).fold(WATCH, Duration::min))
    }

    fn step(&mut self) {
        let now = Instant::now();
        for (source, (press, due)) in &mut self.repeating {
            if now >= *due
                && let Some(held) = self.held.get(source)
            {
                self.keyboard.repeat_volume(held, *press);
                // A delayed tick must never cause a burst of volume changes.
                *due = now + VOLUME_REPEAT;
            }
        }
        self.playing.retain_mut(|m| {
            if m.expires.is_some_and(|end| now >= end) {
                self.keyboard.release_keys(&mut m.held);
                return false;
            }
            true
        });
        let Some(i) = self.playing.iter().position(|m| m.due <= now) else { return };
        let Some(mut m) = self.playing.remove(i) else { return };
        if let Some(step) = m.steps.get(m.next) {
            match step {
                Step::Press(key) => self.keyboard.click(&[*key]),
                Step::Combination(keys) => self.keyboard.click(keys),
                Step::Text(text) => {
                    // Check for a real key or a disconnect between batches.
                    // A Unicode scalar and both its key events stay together.
                    let rest = &text[m.text_offset..];
                    if let Some((end, _)) = rest.char_indices().nth(32) {
                        self.keyboard.text(&rest[..end]);
                        m.text_offset += end;
                        self.playing.push_back(m);
                        return;
                    }
                    self.keyboard.text(rest);
                    m.text_offset = 0;
                }
                Step::Down(key) => self.keyboard.down(&mut m.held, *key),
                Step::Up(key) => self.keyboard.up(&mut m.held, *key),
                Step::Move { x, y } => self.keyboard.desktop.move_mouse(*x, *y),
                Step::Pause(ms) => m.due = now + Duration::from_millis(u64::from(*ms)),
            }
            m.next += 1;
        }
        // A final pause still counts, even if the macro ends with keys down.
        if m.next == m.steps.len() && m.due <= now {
            self.keyboard.release_keys(&mut m.held);
            match m.play {
                Play::Once | Play::Repeat(0..=1) => return,
                Play::Repeat(n) => m.play = Play::Repeat(n - 1),
                Play::WhileHeld | Play::UntilPressedAgain => {}
            }
            m.next = 0;
            m.due = Instant::now() + BETWEEN_PASSES;
        }
        self.playing.push_back(m);
    }
}

pub(crate) fn run(rx: Receiver<Event>, work: Work, desktop: Arc<dyn Desktop>, bindings: Arc<Bindings>, actions: Sender<SceneAction>) {
    let (jobs, requested) = bindings.effective(&[]);
    let mut player = Player {
        live: Arc::new(AtomicBool::new(false)),
        session: Session::Away,
        keyboard: Keyboard::new(desktop),
        work,
        bindings,
        jobs,
        requested,
        active: Vec::new(),
        actions,
        holds: BTreeMap::new(),
        until_up: BTreeSet::new(),
        held: BTreeMap::new(),
        repeating: BTreeMap::new(),
        playing: VecDeque::new(),
    };
    loop {
        let event = match player.wait() {
            Some(wait) => rx.recv_timeout(wait),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let tick = event.is_err();
        match event {
            Ok(Event::Connection(live)) => {
                player.release();
                player.live = live;
                player.offer();
            }
            Ok(Event::Changed(bindings)) => {
                player.bindings = bindings;
                player.apply(true);
            }
            Ok(Event::Scenes(ids)) if player.active != ids => {
                player.active = ids;
                player.apply(false);
            }
            Ok(Event::Key(news)) if player.connected() => player.key(news),
            Ok(Event::DeviceGone(id)) if player.connected() => {
                let missing: BTreeSet<_> =
                    player.held.keys().chain(player.playing.iter().map(|m| &m.source)).filter(|source| source.0 == id).cloned().collect();
                let waiting = player.until_up.len();
                for source in missing {
                    player.up(&source, true);
                }
                if waiting != player.until_up.len() {
                    player.offer();
                }
            }
            Ok(Event::Release) => player.release(),
            Ok(Event::StopMacros) => {
                for mut m in player.playing.drain(..) {
                    player.keyboard.release_keys(&mut m.held);
                }
            }
            Ok(Event::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            #[cfg(test)]
            Ok(Event::Heard(tx)) => {
                let _ = tx.send(());
            }
            _ => {}
        }
        if !player.connected() {
            player.release();
        }
        if !player.playing.is_empty() || !player.repeating.is_empty() || player.keyboard.waiting() || (!player.held.is_empty() && tick) {
            player.refresh();
            if player.connected() {
                player.step();
            }
        }
    }
    player.release();
}
