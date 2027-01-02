// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::VecDeque;

use super::*;

const NOON: u64 = 1_800_000_000_000;

/// As the service does it.
struct Service {
    config: NoCueConfig,
    cued: Vec<Cued>,
    /// The app that has asked for them. After that they only tell since when something has been up.
    is_there: bool,
}

impl Service {
    fn on(&self, now: Now) -> Vec<String> {
        let cued = if self.is_there { &self.cued[..] } else { &[] };
        self.config.scenes_on(cued, now.wall).into_iter().map(|scene| scene.id.clone()).collect()
    }

    fn take(&mut self, request: &Request, now: Now) -> Option<NoCueConfig> {
        match request {
            Request::CuedSince(entries) => {
                self.cued = entries
                    .iter()
                    .map(|entry| {
                        let mut since = entry.since;
                        if since == u64::MAX {
                            since = self.cued.iter().find(|old| old.id == entry.id).map_or(now.wall.now, |old| old.since);
                        }
                        Cued { id: entry.id.clone(), since: since.min(now.wall.now) }
                    })
                    .collect();
                self.is_there = true;
                None
            }
            Request::ChooseScene(id) => {
                self.config.scene = Chosen { id: id.clone(), at: now.wall.now };
                Some(self.config.clone())
            }
            other => panic!("nobody has asked for {other:?}"),
        }
    }
}

struct Story {
    stage: Stage,
    service: Service,
    now: Now,
    /// It takes nothing for the moment.
    is_busy: bool,
    waiting: VecDeque<Request>,
    log: Vec<String>,
}

fn front(name: &str) -> Cue {
    Cue::Front(name.into())
}

fn scene(id: &str, cues: &[Cue]) -> Scene {
    Scene { id: id.into(), name: format!("The {id}"), cues: cues.to_vec(), ..Default::default() }
}

impl Story {
    fn new(scenes: Vec<Scene>) -> Self {
        let service = Service { config: NoCueConfig { scenes, ..Default::default() }, cued: vec![], is_there: false };
        let now = Now { wall: Moment { now: NOON, second: 12 * 3600, weekday: 1 }, at: Instant::now() };
        let mut story = Self { stage: Stage::default(), service, now, is_busy: false, waiting: VecDeque::new(), log: vec![] };
        story.connect();
        story
    }

    /// The app has a connection, and hears how things are.
    fn connect(&mut self) {
        self.waiting.clear();
        self.service.is_there = false;
        let orders = self.stage.connected(self.now);
        self.carry_out(orders);
        self.settings();
    }

    fn settings(&mut self) {
        let orders = self.stage.settings(&self.service.config, self.now);
        self.carry_out(orders);
    }

    fn carry_out(&mut self, orders: Vec<Order>) {
        for order in orders {
            match order {
                Order::Watch(cues) => self.log.push(format!("watch {}", cues.len())),
                Order::Keys(on) => self.log.push(format!("keys [{}]", on.join(" "))),
                Order::Ask(request) => {
                    self.log.push(match &request {
                        Request::CuedSince(entries) => {
                            format!("cued [{}]", entries.iter().map(|c| c.id.as_str()).collect::<Vec<_>>().join(" "))
                        }
                        Request::ChooseScene(id) => format!("choose {id:?}"),
                        other => panic!("{other:?}"),
                    });
                    self.waiting.push_back(request);
                }
            }
        }
        while let Some(request) = self.waiting.pop_front_if(|_| !self.is_busy) {
            let config = self.service.take(&request, self.now);
            let orders = self.stage.answered(&request, config.as_ref(), self.now);
            self.carry_out(orders);
        }
    }

    fn pass(&mut self, milliseconds: u32) {
        self.now.wall.now += u64::from(milliseconds);
        self.now.wall.second = (self.now.wall.second + milliseconds / 1000) % 86_400;
        self.now.at += Duration::from_millis(milliseconds.into());
    }

    fn seconds(&mut self, number: u32) {
        for _ in 0..number {
            self.pass(1000);
            let orders = self.stage.state(&self.service.on(self.now), self.now);
            self.carry_out(orders);
        }
    }

    fn met(&mut self, cues: &[Cue]) {
        self.pass(10);
        let orders = self.stage.met(cues.to_vec(), &[], self.now);
        self.carry_out(orders);
    }

    fn hold(&mut self, id: &str, is_down: bool) {
        self.pass(10);
        let orders = self.stage.hold(id.into(), is_down, self.now);
        self.carry_out(orders);
    }

    fn choose(&mut self, id: &str) {
        self.pass(10);
        let orders = self.stage.choose(id.into(), self.now);
        self.carry_out(orders);
    }

    /// In the app, for example.
    fn choose_elsewhere(&mut self, id: Option<&str>) {
        self.pass(10);
        self.service.config.scene = Chosen { id: id.map(Into::into), at: self.now.wall.now };
        self.settings();
    }

    /// What has happened since the last time.
    fn news(&mut self) -> String {
        std::mem::take(&mut self.log).join(", ")
    }

    fn on(&self) -> String {
        self.stage.on.join(" ")
    }
}

#[test]
fn a_mixed_scene_needs_the_desktop_and_every_other_condition() {
    let game = front("game.exe");
    let cue = Cue::Sensor { id: "chip".into(), above: true, threshold: 60, margin: 2 };
    let hours = Cue::Weekly { days: 2, from: 0, until: 800 };
    let group = Scene { require_all: true, ..scene("focus", &[game.clone(), Cue::Dark, cue, hours]) };
    let mut s = Story::new(vec![group]);
    assert_eq!(s.news(), "watch 2");
    let read = |s: &mut Story, value: Option<f64>| {
        s.pass(1000);
        let state = SystemState {
            scenes: s.service.on(s.now),
            values: value.into_iter().map(|v| ("chip".into(), v)).collect(),
            ..Default::default()
        };
        let orders = s.stage.observe(&state, s.now);
        s.carry_out(orders);
        assert_eq!(s.service.on(s.now), s.stage.on);
    };
    s.met(std::slice::from_ref(&game));
    read(&mut s, Some(61.0));
    assert_eq!(s.on(), "");
    s.met(&[game, Cue::Dark]);
    assert_eq!(s.on(), "focus");
    s.choose_elsewhere(None);
    read(&mut s, Some(59.0));
    assert_eq!(s.on(), "");
    read(&mut s, None);
    read(&mut s, Some(59.0));
    assert_eq!(s.on(), "");
    read(&mut s, Some(60.0));
    assert_eq!(s.on(), "focus");
    s.met(&[]);
    assert_eq!(s.on(), "");
    s.hold("focus", true);
    assert_eq!(s.on(), "focus");
    s.hold("focus", false);
    assert_eq!(s.on(), "");
}

#[test]
fn without_scenes_nothing_ever_happens() {
    let mut story = Story::new(vec![]);
    story.seconds(5);
    story.connect();
    story.seconds(5);
    assert_eq!(story.news(), "");
    // Nor does anybody watch for scenes that only come by hand or by the clock.
    let mut story = Story::new(vec![scene("a", &[]), scene("night", &[Cue::Daily { from: 12 * 60 + 1, until: 13 * 60 }])]);
    story.seconds(58);
    assert_eq!(story.news(), "cued []", "once for every connection");
    story.seconds(2);
    assert_eq!(story.news(), "keys [night]");
    story.seconds(3700);
    assert_eq!(story.news(), "keys []");
}

#[test]
fn a_cue_reaches_the_service_first_and_then_the_keys_and_nothing_is_said_twice() {
    let mut story = Story::new(vec![scene("a", &[front("game.exe")]), scene("b", &[Cue::Locked, front("game.exe")])]);
    story.seconds(2);
    assert_eq!(story.news(), "watch 2", "nobody has looked yet");
    story.met(&[front("game.exe")]);
    assert_eq!(story.news(), "cued [a b], keys [a b]");
    story.seconds(10);
    story.settings();
    assert_eq!(story.news(), "");
    story.met(&[Cue::Locked]);
    assert_eq!(story.news(), "cued [b], keys [b]");
    story.met(&[]);
    assert_eq!(story.news(), "cued [], keys []");
    story.seconds(10);
    assert_eq!(story.news(), "");
}

#[test]
fn every_new_connection_hears_what_is_up() {
    let mut story = Story::new(vec![scene("a", &[Cue::Locked])]);
    story.met(&[Cue::Locked]);
    story.news();
    story.stage.disconnected();
    story.pass(5000);
    let mut orders = story.stage.met(vec![], &[], story.now);
    orders.append(&mut story.stage.met(vec![Cue::Locked], &[], story.now));
    assert!(orders.iter().all(|order| matches!(order, Order::Keys(_))), "there is nobody to ask: {orders:?}");
    story.connect();
    assert_eq!(story.news(), "cued [a]");
    story.met(&[]);
    story.news();
    story.connect();
    assert_eq!(story.news(), "cued []", "also that nothing is up");
}

#[test]
fn other_scenes_mean_another_watch_but_no_gap() {
    let mut story = Story::new(vec![scene("a", &[Cue::Locked])]);
    story.met(&[Cue::Locked]);
    story.news();
    // Everything else about a scene is of no interest here.
    story.service.config.scenes[0].name = "Another name".into();
    story.service.config.scenes[0].profile_id = Some("max".into());
    story.settings();
    assert_eq!(story.news(), "");
    story.service.config.scenes.insert(0, scene("b", &[Cue::Locked, Cue::Dark]));
    story.settings();
    assert_eq!(story.news(), "watch 2, cued [b a], keys [b a]");
    story.service.config.scenes[1].cues = vec![Cue::Dark];
    story.settings();
    assert_eq!(story.news(), "cued [b], keys [b]", "the same is to be watched as before");
    story.service.config.scenes.remove(0);
    story.settings();
    assert_eq!(story.news(), "watch 1, cued [], keys []");
    story.service.config.scenes.clear();
    story.settings();
    assert_eq!(story.news(), "watch 0");
}

#[test]
fn a_choice_with_a_key_counts_at_once_also_when_the_service_is_slow() {
    let mut story = Story::new(vec![scene("a", &[]), scene("b", &[])]);
    story.news();
    story.is_busy = true;
    story.choose("a");
    assert_eq!(story.news(), "choose Some(\"a\"), keys [a]");
    // Something else has changed before the service gets to it. And its state is still the old one.
    story.settings();
    story.seconds(4);
    assert_eq!((story.news(), story.on()), (String::new(), "a".into()));
    story.choose("b");
    assert_eq!(story.news(), "choose Some(\"b\"), keys [b]", "the next press of the same key goes on from there");
    story.is_busy = false;
    story.carry_out(vec![]);
    story.seconds(10);
    assert_eq!((story.news(), story.on(), story.service.config.scene.id.as_deref()), (String::new(), "b".into(), Some("b")));
    story.choose_elsewhere(None);
    assert_eq!(story.news(), "keys []");
    story.choose("gone");
    assert_eq!(story.news(), "", "nobody can choose what is not there");
}

#[test]
fn a_choice_that_the_service_refuses_is_taken_back() {
    let mut story = Story::new(vec![scene("a", &[]), scene("b", &[])]);
    story.choose("a");
    story.is_busy = true;
    story.choose("b");
    story.news();
    let request = story.waiting.pop_front().unwrap();
    let orders = story.stage.refused(&request, story.now);
    story.carry_out(orders);
    assert_eq!(story.news(), "keys [a]");
    // The same when the connection is lost on the way.
    story.choose("b");
    story.is_busy = false;
    story.stage.disconnected();
    story.connect();
    story.seconds(5);
    assert_eq!(story.on(), "a");
}

#[test]
fn the_user_has_the_last_word_until_a_cue_comes_again() {
    let mut story = Story::new(vec![scene("a", &[]), scene("game", &[front("game.exe")])]);
    story.met(&[front("game.exe")]);
    story.choose("a");
    assert_eq!(story.on(), "a");
    story.seconds(5);
    story.met(&[]);
    story.met(&[front("game.exe")]);
    assert_eq!(story.on(), "a game");
    story.seconds(5);
    assert_eq!(story.on(), "a game");
}

#[test]
fn a_key_brings_up_a_scene_while_it_is_down_even_one_that_is_over() {
    let mut story = Story::new(vec![scene("game", &[front("game.exe")]), scene("aim", &[])]);
    story.news();
    story.hold("aim", true);
    assert_eq!(story.news(), "cued [aim], keys [aim]");
    story.seconds(20);
    story.hold("aim", false);
    assert_eq!(story.news(), "cued [], keys []");
    story.met(&[front("game.exe")]);
    story.choose_elsewhere(None);
    story.news();
    story.hold("game", true);
    assert_eq!(story.news(), "cued [], cued [game], keys [game]", "it has to end before it can begin");
    story.seconds(5);
    // It goes on without the key, because the game is still there.
    story.hold("game", false);
    story.seconds(5);
    assert_eq!((story.news(), story.on()), (String::new(), "game".into()));
    story.hold("gone", true);
    assert_eq!(story.news(), "");
}

#[test]
fn dismissal_survives_a_lost_service_and_a_backwards_clock() {
    let mut story = Story::new(vec![scene("game", &[front("game.exe")])]);
    story.met(&[front("game.exe")]);
    story.now.wall.now -= 7_200_000;
    story.seconds(1);
    let corrected = story.now.wall.now;
    story.seconds(300);
    story.choose_elsewhere(None);
    assert_eq!(story.on(), "");
    story.service.cued.clear();
    story.connect();
    assert_eq!(story.service.cued[0].since, corrected);
    assert_eq!(story.service.on(story.now), Vec::<String>::new());
}

#[test]
fn on_first_look_the_programs_start_time_distinguishes_a_restart_from_a_dismissal() {
    let running = Cue::Running("game.exe".into());
    let mut story = Story::new(vec![scene("game", std::slice::from_ref(&running))]);
    story.met(std::slice::from_ref(&running));
    story.choose_elsewhere(None);
    let choice = story.now.wall.now;
    story.pass(5000);
    for (start, expected) in [(choice - 1, ""), (choice + 1, "game")] {
        story.stage = Stage::default();
        story.connect();
        let orders = story.stage.met(vec![running.clone()], &[(running.clone(), start)], story.now);
        story.carry_out(orders);
        assert_eq!(story.on(), expected);
        assert_eq!(story.service.cued[0].since, start);
    }
}

#[test]
fn if_the_service_sees_it_differently_for_long_it_is_right() {
    let mut story = Story::new(vec![scene("game", &[front("game.exe")]), scene("lock", &[Cue::Locked])]);
    story.met(&[front("game.exe")]);
    story.choose_elsewhere(None);
    story.seconds(3);
    // The app starts again. Now it takes the game for something new, and the service knows better.
    story.stage = Stage::default();
    story.connect();
    story.news();
    story.met(&[front("game.exe")]);
    story.seconds(3);
    assert_eq!((story.news(), story.on()), ("cued [game], keys [game]".into(), "game".into()));
    story.seconds(1);
    assert_eq!(story.news(), "keys []");
    // From then on it knows that too.
    story.met(&[front("game.exe"), Cue::Locked]);
    assert_eq!(story.news(), "cued [game lock], keys [lock]");
    story.seconds(30);
    assert_eq!(story.news(), "");
    story.met(&[]);
    story.met(&[front("game.exe")]);
    story.seconds(30);
    assert_eq!(story.on(), "game");
}

#[test]
fn a_service_that_says_something_else_whatever_happens_here_is_followed_without_flicker() {
    let mut story = Story::new(vec![scene("a", &[Cue::Locked]), scene("b", &[])]);
    story.met(&[]);
    story.news();
    let state = |story: &mut Story, on: &[&str]| {
        story.pass(1000);
        let on: Vec<String> = on.iter().map(|id| id.to_string()).collect();
        let orders = story.stage.state(&on, story.now);
        story.carry_out(orders);
        story.news()
    };
    for _ in 0..3 {
        assert_eq!(state(&mut story, &["b"]), "");
    }
    assert_eq!(state(&mut story, &["b"]), "keys [b]");
    for _ in 0..20 {
        assert_eq!(state(&mut story, &["b"]), "");
    }
    assert_eq!(state(&mut story, &["b", "a"]), "keys [b a]", "at once, because nobody here knows better");
    // Something happens here, so it counts again what is known here.
    story.met(&[Cue::Locked]);
    assert_eq!(story.news(), "cued [a], keys [a]");
    assert_eq!(state(&mut story, &["a"]), "");
    assert_eq!(state(&mut story, &["b"]), "");
}

#[test]
fn what_the_service_has_refused_is_said_again_a_little_later() {
    let mut story = Story::new(vec![scene("a", &[Cue::Locked])]);
    story.news();
    story.is_busy = true;
    story.met(&[Cue::Locked]);
    let request = story.waiting.pop_front().unwrap();
    let orders = story.stage.refused(&request, story.now);
    story.carry_out(orders);
    story.is_busy = false;
    assert_eq!(story.news(), "cued [a], keys [a]");
    story.seconds(3);
    assert!(!story.news().contains("cued"));
    story.seconds(4);
    assert_eq!((story.news().matches("cued").count(), story.on()), (1, "a".into()));
}

#[test]
fn whatever_happens_both_sides_soon_agree() {
    let cues = [front("game.exe"), Cue::Running("tool.exe".into()), Cue::Locked, Cue::Dark];
    let mut seed = 1u32;
    let mut next = |most: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % most
    };
    let night = Cue::Daily { from: 12 * 60 + 2, until: 12 * 60 + 9 };
    let all = |a: usize, b: usize| {
        vec![
            scene("s0", &[cues[a].clone(), cues[b].clone()]),
            scene("s1", std::slice::from_ref(&night)),
            scene("s2", &[]),
            scene("s3", &[cues[b].clone(), night.clone()]),
        ]
    };
    for round in 0..200 {
        let mut story = Story::new(all(0, 1));
        // Neither side forgets anything in every other round, so they always agree at once. Otherwise that may take as long as the patience,
        // and as long again if the night begins in the meantime.
        let is_smooth = round % 2 == 0;
        for step in 0..80 {
            let id = format!("s{}", next(5));
            match next(if is_smooth { 10 } else { 12 }) {
                0..=3 => {
                    let met: Vec<_> = cues.iter().filter(|_| next(2) == 0).cloned().collect();
                    story.met(&met);
                }
                4 => story.hold(&id, true),
                5 => story.hold(&id, false),
                6 => story.choose(&id),
                7 => story.choose_elsewhere((next(2) == 0).then_some(id.as_str())),
                8 => {
                    story.service.config.scenes = all(next(4) as usize, next(4) as usize);
                    story.settings();
                }
                9 => {
                    story.is_busy = true;
                    story.seconds(next(4));
                }
                10 => {
                    let met = story.stage.met.clone();
                    story.stage = Stage::default();
                    story.connect();
                    story.met(&met);
                }
                _ => {
                    // The service has been started again, and knows nothing any more.
                    story.service.cued.clear();
                    story.connect();
                }
            }
            story.is_busy = false;
            story.carry_out(vec![]);
            story.seconds(if is_smooth { 1 } else { 8 });
            let log = story.log.join(", ");
            assert_eq!(story.stage.on, story.service.on(story.now), "round {round}, step {step}: {log}");
        }
    }
}
