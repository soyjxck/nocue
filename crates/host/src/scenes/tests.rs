// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use nocue_core::{
    config::NoCueConfig,
    key::KeyNews,
    scene::{Chosen, Scene},
};

struct App;
impl Hands for App {
    fn session(&self) -> u32 {
        7
    }
    fn tell(&self, _: &KeyNews) -> bool {
        unreachable!()
    }
    fn is_there(&self) -> bool {
        true
    }
}

fn game(since: u64) -> Vec<Cued> {
    vec![Cued { id: "game".into(), since }]
}

fn is_up(stage: &Stage, dismissed: u64, now: u64) -> bool {
    let config = NoCueConfig {
        scenes: vec![Scene { id: "game".into(), ..Default::default() }],
        scene: Chosen { id: None, at: dismissed },
        ..Default::default()
    };
    !config.scenes_on(&stage.of(7, now), Moment { now, ..Default::default() }).is_empty()
}

#[test]
fn a_dismissed_program_stays_down_across_service_restart_until_the_program_restarts() {
    let app = Arc::new(App);
    let stage = Stage::default();
    stage.ask_since(app.clone(), game(100), 120);
    assert!(!is_up(&stage, 150, 200));

    let restarted = Stage::default();
    restarted.ask_since(app, game(100), 300);
    assert!(!is_up(&restarted, 150, 301));
    // A new app observed a different instance of the same program, with no intervening empty list.
    restarted.ask_since(Arc::new(App), game(400), 500);
    assert!(is_up(&restarted, 150, 501));
}

#[test]
fn an_observed_clock_rollback_sticks_even_without_another_request() {
    let stage = Stage::default();
    stage.ask(Arc::new(App), vec!["game".into()], 10_000);
    assert!(stage.of(8, 8_000).is_empty());
    assert!(!is_up(&stage, 8_005, 8_006));
    assert_eq!(stage.of(7, 10_500), game(8_000));
    stage.ask(Arc::new(App), vec!["game".into()], 7_000);
    assert_eq!(stage.of(7, 7_010), game(7_000));
}

#[test]
fn future_and_unknown_program_starts_cannot_override_a_later_choice() {
    let stage = Stage::default();
    stage.ask_since(Arc::new(App), game(10_000), 8_000);
    assert_eq!(stage.of(7, 8_005), game(8_000));
    stage.ask_since(Arc::new(App), game(u64::MAX), 8_100);
    assert!(!is_up(&stage, 8_050, 8_200));
    stage.ask(Arc::new(App), vec![], 8_300);
    stage.ask_since(Arc::new(App), game(u64::MAX), 8_400);
    assert!(is_up(&stage, 8_050, 8_500));
}
