// SPDX-License-Identifier: GPL-3.0-or-later
//! Scenes: what is different for a while, because the user has chosen it, because of the program in front, or because it is night.
//!
//! Several can be on at once, one on top of the other: first the one that the user has chosen, then those that something else has brought up, in
//! the order of the list. Whatever a scene leaves open stays as it is without it.
//!
//! The user has the last word. Whatever was up when they chose a scene, or chose to have none, is over until it comes again.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    config::{LightingConfig, NoCueConfig, ScreenConfig},
    option::{OptionValue, Options},
};

/// More than this are dropped by `ConfigRules::normalize`.
pub const MAX_SCENES: usize = 50;
/// For one scene.
pub const MAX_CUES: usize = 50;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Scene {
    pub id: String,
    pub name: String,
    /// The cooling profile to follow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    /// In place of all the lights as they usually are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lighting: Option<LightingConfig>,
    /// In place of whatever the pump screens show. How they are turned does not count, because that depends on how the pump is mounted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<ScreenConfig>,
    /// The same for single ones, by device id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub screens: BTreeMap<String, ScreenConfig>,
    /// By device id, for example the sensitivity of a mouse. Only what a device forgets by itself: an option that `is_kept` or `reopens` stays as it is.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, Options>,
    /// What brings it up by itself. One of them is enough.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cues: Vec<Cue>,
}

/// Brings a scene up, and takes it down again when it is over. Only the app knows about programs, monitors and the lock screen, and tells the
/// service with `Request::Cued`. The service sees to the time of day, so that works without anybody signed in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cue {
    /// While this program is in front: see `is_meant`.
    Front(String),
    /// While this program runs, also behind others.
    Running(String),
    /// While the PC is locked.
    Locked,
    /// While the monitors are off.
    Dark,
    /// Every day between these minutes after midnight. May go past midnight.
    Daily { from: u16, until: u16 },
}

/// Which scene the user has chosen by hand.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Chosen {
    /// `None`: everything as usual.
    pub id: Option<String>,
    /// When, in milliseconds since 1970.
    pub at: u64,
}

/// A scene that somebody else has brought up, and since when, in milliseconds since 1970.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cued {
    pub id: String,
    pub since: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moment {
    /// Milliseconds since 1970.
    pub now: u64,
    /// Seconds since midnight, by the clock on the wall.
    pub second: u32,
}

const DAY: u32 = 24 * 60;

/// Whether a cue means this program. It names the file, for example `game.exe`, or the last parts of its path if several programs are called that:
/// `Some Game\game.exe`. Upper and lower case do not matter.
pub fn is_meant(cue: &str, path: &str) -> bool {
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    let mut path = path.chars().rev();
    !cue.is_empty() && cue.chars().rev().all(|c| path.next().is_some_and(|p| same(c, p))) && path.next().is_none_or(|border| border == '\\')
}

impl Cue {
    /// Since when it has been this time of day, in milliseconds since 1970. `None` if it is not, and for every other cue.
    fn daily_since(&self, moment: Moment) -> Option<u64> {
        let Self::Daily { from, until } = *self else { return None };
        // Both count from its beginning, so it does not matter where midnight is.
        let after = |minute: u32| (minute % DAY + DAY - u32::from(from) % DAY) % DAY;
        let gone = after(moment.second / 60) * 60 + moment.second % 60;
        (gone < after(until.into()) * 60).then(|| moment.now.saturating_sub(u64::from(gone) * 1000))
    }
}

impl NoCueConfig {
    /// The scenes that are on now, the one on top last. `cued`: those that somebody else has brought up.
    pub fn scenes_on(&self, cued: &[Cued], moment: Moment) -> Vec<&Scene> {
        // A choice from the future means that somebody has set the clock back since.
        let chosen_at = if self.scene.at > moment.now { 0 } else { self.scene.at };
        let is_up = |scene: &&Scene| {
            let cued = cued.iter().filter(|cued| cued.id == scene.id).map(|cued| cued.since);
            cued.chain(scene.cues.iter().filter_map(|cue| cue.daily_since(moment))).any(|since| since > chosen_at)
        };
        let is_chosen = |scene: &&Scene| self.scene.id.as_ref() == Some(&scene.id);
        let chosen = self.scenes.iter().find(is_chosen).filter(|scene| !is_up(scene));
        chosen.into_iter().chain(self.scenes.iter().filter(is_up)).collect()
    }

    /// These settings with the scenes that are on, the one on top last. Nobody needs the scenes themselves after that, so they are left out.
    /// `passes`: whether a device forgets an option by itself, by the ids of both.
    pub fn with_scenes(&self, on: &[&Scene], passes: impl Fn(&str, &str) -> bool) -> Self {
        let turned_like = |screen: &ScreenConfig, usual: &ScreenConfig| ScreenConfig { rotation: usual.rotation, ..screen.clone() };
        let mut config = Self {
            version: self.version,
            cooling: self.cooling.clone(),
            lighting: self.lighting.clone(),
            screen: self.screen.clone(),
            screens: self.screens.clone(),
            devices: self.devices.clone(),
            general: self.general.clone(),
            groups: self.groups.clone(),
            scenes: Vec::new(),
            scene: self.scene.clone(),
        };
        for scene in on {
            if let Some(id) = &scene.profile_id {
                config.cooling.active_profile_id.clone_from(id);
            }
            if let Some(lighting) = &scene.lighting {
                config.lighting.clone_from(lighting);
            }
            if let Some(screen) = &scene.screen {
                for usual in config.screens.values_mut().chain([&mut config.screen]) {
                    *usual = turned_like(screen, usual);
                }
            }
            for (id, screen) in &scene.screens {
                let screen = turned_like(screen, config.screen_of(id));
                config.screens.insert(id.clone(), screen);
            }
            for (id, options) in &scene.options {
                let passing: Options =
                    options.iter().filter(|(option, _)| passes(id, option)).map(|(k, v)| (k.clone(), v.clone())).collect();
                if !passing.is_empty() {
                    config.devices.entry(id.clone()).or_default().options.extend(passing);
                }
            }
        }
        config
    }

    /// Keeps what the user has changed at the device itself where it came from: in the scene on top that says something about it, or among the
    /// usual settings. `on`: the ids of the scenes that are on, the one on top last, and none if a scene cannot change this option.
    pub fn keep_option(&mut self, on: &[String], device_id: &str, option: &str, value: OptionValue) {
        for id in on.iter().rev() {
            let scene = self.scenes.iter_mut().find(|scene| scene.id == *id);
            if let Some(kept) = scene.and_then(|scene| scene.options.get_mut(device_id)?.get_mut(option)) {
                *kept = value;
                return;
            }
        }
        self.devices.entry(device_id.into()).or_default().options.insert(option.into(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CoolingConfig, DeviceConfig};

    const HOUR: u32 = 60 * 60;
    /// Noon of some day.
    const NOON: Moment = Moment { now: 1_800_000_000_000, second: 12 * HOUR };

    fn later(moment: Moment, seconds: u32) -> Moment {
        Moment { now: moment.now + u64::from(seconds) * 1000, second: (moment.second + seconds) % (24 * HOUR) }
    }

    fn scene(id: &str, cues: Vec<Cue>) -> Scene {
        Scene { id: id.into(), cues, ..Default::default() }
    }

    fn on(config: &NoCueConfig, cued: &[(&str, u64)], moment: Moment) -> String {
        let cued: Vec<_> = cued.iter().map(|&(id, since)| Cued { id: id.into(), since }).collect();
        config.scenes_on(&cued, moment).iter().map(|scene| scene.id.as_str()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn a_program_is_known_by_the_end_of_its_path() {
        let path = r"C:\Games\Some Game\Binaries\Game.exe";
        for cue in ["game.exe", "GAME.EXE", r"binaries\game.exe", r"some game\Binaries\Game.exe", path] {
            assert!(is_meant(cue, path), "{cue}");
        }
        for cue in [
            "",
            "ame.exe",
            "game",
            r"\game.exe\",
            r"other\game.exe",
            r"D:\Games\Some Game\Binaries\Game.exe",
            r"X\C:\Games\Some Game\Binaries\Game.exe",
        ] {
            assert!(!is_meant(cue, path), "{cue}");
        }
        assert!(is_meant("ÜBER.exe", r"C:\über.EXE") && is_meant("game.exe", "game.exe") && !is_meant("game.exe", ""));
    }

    #[test]
    fn a_time_of_day_may_go_past_midnight() {
        let since = |from, until, hour: u32, minute: u32| {
            let moment = Moment { now: NOON.now, second: hour * HOUR + minute * 60 + 30 };
            Cue::Daily { from, until }.daily_since(moment).map(|since| (NOON.now - since) / 1000)
        };
        let (evening, morning) = (23 * 60, 7 * 60);
        assert_eq!(since(evening, morning, 23, 0), Some(30));
        assert_eq!(since(evening, morning, 6, 59), Some(7 * 3600 + 59 * 60 + 30));
        assert_eq!((since(evening, morning, 7, 0), since(evening, morning, 22, 59)), (None, None));
        assert_eq!(since(morning, evening, 12, 0), Some(5 * 3600 + 30));
        assert_eq!((since(morning, evening, 23, 0), since(morning, evening, 6, 59)), (None, None));
        // Nobody can mean that, and nothing is better than everything.
        assert!((0..24).all(|hour| since(evening, evening, hour, 0).is_none()));
        // The rules do not let such numbers through, but whoever asks must not care.
        assert!((0..24).all(|hour| since(u16::MAX, 0, hour, 0).is_none() || hour >= u32::from(u16::MAX) % DAY / 60));
    }

    #[test]
    fn the_order_of_the_list_decides_which_is_on_top() {
        let mut config = NoCueConfig { scenes: ["a", "b", "c"].map(|id| scene(id, vec![])).into(), ..Default::default() };
        assert_eq!(on(&config, &[], NOON), "");
        assert_eq!(on(&config, &[("c", 5), ("gone", 5), ("a", 7)], NOON), "a c");
        config.scene.id = Some("b".into());
        assert_eq!(on(&config, &[("c", 5), ("a", 7)], NOON), "b a c", "what the user has chosen lies below what comes and goes");
        assert_eq!(on(&config, &[("c", 5), ("b", 7)], NOON), "b c", "each is there once");
        assert_eq!(on(&config, &[("a", 5), ("b", 7)], NOON), "a b", "one that comes up by itself too is where the list has it");
        config.scene.id = Some("gone".into());
        assert_eq!(on(&config, &[("a", 5)], NOON), "a");
    }

    #[test]
    fn the_user_has_the_last_word_until_something_begins_again() {
        let night = scene("night", vec![Cue::Daily { from: 23 * 60, until: 7 * 60 }]);
        let mut config = NoCueConfig { scenes: vec![night, scene("game", vec![])], ..Default::default() };
        let evening = later(NOON, 11 * HOUR + 1800);
        let game = evening.now - 60_000;
        assert_eq!(on(&config, &[("game", game)], evening), "night game");
        // Half an hour later everything is to be as usual, and so it stays, also after a restart of the PC.
        config.scene = Chosen { id: None, at: evening.now };
        assert_eq!(on(&config, &[("game", game)], later(evening, 1)), "");
        assert_eq!(on(&config, &[("game", game)], later(evening, 7 * HOUR)), "");
        // The game comes to the front once more, and the next evening begins.
        assert_eq!(on(&config, &[("game", evening.now + 1)], later(evening, 1)), "game");
        assert_eq!(on(&config, &[], later(evening, 23 * HOUR)), "");
        assert_eq!(on(&config, &[], later(evening, 23 * HOUR + 1800)), "night");
        // Somebody has set the clock back by a year.
        let earlier = Moment { now: evening.now - 365 * 86_400_000, ..evening };
        assert_eq!(on(&config, &[("game", earlier.now - 1)], earlier), "night game");
    }

    #[test]
    fn a_scene_changes_only_what_it_names() {
        let screen = |brightness, rotation| ScreenConfig { brightness, rotation, ..Default::default() };
        let options = |list: &[(&str, i32)]| -> Options { list.iter().map(|&(id, n)| (id.into(), OptionValue::Number(n))).collect() };
        let config = NoCueConfig {
            cooling: CoolingConfig { active_profile_id: "quiet".into(), ..Default::default() },
            screen: screen(10, 90),
            screens: [("own".into(), screen(20, 180))].into(),
            devices: [(
                "mouse".into(),
                DeviceConfig { control: Some(true), options: options(&[("dpi", 800), ("sleep", 5)]), ..Default::default() },
            )]
            .into(),
            ..Default::default()
        };
        let nothing = Scene::default();
        let mut same = config.with_scenes(&[&nothing], |_, _| true);
        assert_eq!(same, config);
        same.scenes = vec![nothing.clone()];
        assert_eq!(same.with_scenes(&[], |_, _| true), config);

        let below = Scene {
            profile_id: Some("max".into()),
            lighting: Some(LightingConfig { brightness: 7, ..Default::default() }),
            screen: Some(screen(30, 0)),
            options: [
                ("mouse".into(), options(&[("dpi", 400), ("sleep", 1)])),
                ("new".into(), options(&[("x", 1)])),
                ("other".into(), options(&[("sleep", 1)])),
            ]
            .into(),
            ..Default::default()
        };
        let above = Scene {
            lighting: Some(LightingConfig { enabled: false, ..Default::default() }),
            screens: [("third".into(), screen(40, 0))].into(),
            options: [("mouse".into(), options(&[("dpi", 3200)]))].into(),
            ..Default::default()
        };
        let both = config.with_scenes(&[&below, &above], |_, option| option != "sleep");
        assert_eq!(both.cooling.active_profile_id, "max");
        assert!(!both.lighting.enabled && both.lighting.brightness == 100, "all of the lights come from one scene");
        assert_eq!(both.screen, screen(30, 90), "how the pump is mounted does not change");
        assert_eq!(both.screens, [("own".into(), screen(30, 180)), ("third".into(), screen(40, 90))].into());
        let mouse = &both.devices["mouse"];
        assert_eq!((mouse.control, &mouse.options), (Some(true), &options(&[("dpi", 3200), ("sleep", 5)])));
        assert_eq!(both.devices["new"].options, options(&[("x", 1)]));
        assert!(!both.devices.contains_key("other"), "nothing is left of what cannot be changed for a while");
    }

    #[test]
    fn a_change_at_the_device_goes_where_the_value_came_from() {
        let dpi = |n| -> Options { [("dpi".into(), OptionValue::Number(n))].into() };
        let with = |id: &str, n| Scene { options: [("mouse".into(), dpi(n))].into(), ..scene(id, vec![]) };
        let mut config = NoCueConfig { scenes: vec![with("a", 1), with("b", 2), scene("c", vec![])], ..Default::default() };
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        config.keep_option(&ids(&["a", "b", "c"]), "mouse", "dpi", OptionValue::Number(9));
        assert_eq!((&config.scenes[0].options["mouse"], &config.scenes[1].options["mouse"]), (&dpi(1), &dpi(9)));
        assert!(config.devices.is_empty());
        for on in [&["c"][..], &["gone"], &[]] {
            config.keep_option(&ids(on), "mouse", "dpi", OptionValue::Number(7));
            assert_eq!(config.devices["mouse"].options, dpi(7));
            config.devices.clear();
        }
    }
}
