// SPDX-License-Identifier: GPL-3.0-or-later
//! From scenes to what has to be watched for them, and back.
use nocue_core::scene::{Cue, Scene};

/// What has to be watched for these scenes, each thing once. Not the time of day: that is the service's business.
pub(crate) fn wanted(scenes: &[Scene]) -> Vec<Cue> {
    let mut all = Vec::new();
    for cue in scenes.iter().flat_map(|scene| &scene.cues) {
        if cue.desktop() && !all.contains(cue) {
            all.push(cue.clone());
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(id: &str, cues: &[Cue]) -> Scene {
        Scene { id: id.into(), cues: cues.to_vec(), ..Default::default() }
    }

    #[test]
    fn each_cue_is_watched_once_and_brings_up_every_scene_that_has_it() {
        let game = || Cue::Front("game.exe".into());
        let night = Cue::Daily { from: 0, until: 60 };
        let scenes = [scene("a", &[game(), Cue::Locked]), scene("b", &[night]), scene("c", &[Cue::Dark, game()])];
        assert_eq!(wanted(&scenes), [game(), Cue::Locked, Cue::Dark]);
        assert!(wanted(&scenes[1..2]).is_empty(), "the time of day is the service's business");
        let signals = nocue_core::scene::Signals::default();
        let up = |met: &[Cue]| {
            scenes.iter().filter(|s| signals.desktop_match(s, met, Default::default())).map(|s| s.id.as_str()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!([up(&[]), up(&[game()]), up(&[Cue::Dark, Cue::Locked]), up(&[Cue::Running("game.exe".into())])], ["", "a c", "a c", ""]);
    }
}
