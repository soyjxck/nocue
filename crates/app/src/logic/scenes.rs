// SPDX-License-Identifier: GPL-3.0-or-later
//! Scenes in words: what each of them changes, what brings it up, and why it is on. And new ones with a name of their own.

use nocue_core::{
    color::Rgb,
    config::{CoolingProfile, EffectKind, EffectSettings, LightingConfig, MAX_NAME, ScreenConfig, ScreenFace},
    scene::{Cue, MAX_SCENES, Scene},
};

use super::{names, units};

const DAY: u16 = 24 * 60;

/// The idea that needs to know which program.
pub const FOR_A_PROGRAM: &str = "program";

/// Scenes to begin with. They start out from what is usual, so that whatever they don't name stays the way the user has it.
pub fn idea(id: &str, lighting: Option<&LightingConfig>, screen: Option<&ScreenConfig>) -> Option<Scene> {
    const AMBER: Rgb = Rgb::new(0xFF, 0x8A, 0x2B);
    let lighting = lighting.cloned().unwrap_or_default();
    Some(match id {
        "night" => Scene {
            name: "Night".into(),
            profile_id: Some("quiet".into()),
            lighting: Some(LightingConfig {
                enabled: true,
                brightness: 25,
                effect: EffectSettings { colors: vec![AMBER], ..EffectSettings::usual(EffectKind::Static) },
                zone_overrides: Default::default(),
            }),
            screen: screen.map(|usual| ScreenConfig { face: ScreenFace::Clock, brightness: 15, accent: AMBER, ..usual.clone() }),
            cues: vec![Cue::Daily { from: 22 * 60, until: 7 * 60 }],
            ..Default::default()
        },
        FOR_A_PROGRAM => Scene { name: "Game".into(), profile_id: Some("performance".into()), ..Default::default() },
        "dark" => Scene { name: "Lights off".into(), lighting: Some(LightingConfig { enabled: false, ..lighting }), ..Default::default() },
        _ => return None,
    })
}

/// "While game.exe is in front".
pub fn says(cue: &Cue) -> String {
    match cue {
        Cue::Front(program) => format!("While {} is in front", file_name(program)),
        Cue::Running(program) => format!("While {} is running", file_name(program)),
        Cue::Locked => "While the PC is locked".into(),
        Cue::Dark => "While the monitors are off".into(),
        Cue::Daily { from, until } => format!("Every day from {} to {}", units::clock((*from).into()), units::clock((*until).into())),
        Cue::Weekly { from, until, days } => {
            let labels = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
            let days = labels.into_iter().enumerate().filter_map(|(i, day)| (days & (1 << ((i + 1) % 7)) != 0).then_some(day));
            format!("{} from {} to {}", days.collect::<Vec<_>>().join(", "), units::clock((*from).into()), units::clock((*until).into()))
        }
        Cue::Sensor { id, above, threshold, .. } => format!("While {id} is {} {threshold}", if *above { "at least" } else { "at most" }),
        Cue::Alert { critical: true } => "While there is a critical alert".into(),
        Cue::Alert { critical: false } => "While there is a warning or critical alert".into(),
    }
}

/// Without the folders in front, which only say which of several programs with this name is meant.
fn file_name(program: &str) -> &str {
    program.rsplit('\\').next().unwrap_or(program)
}

/// What brings a scene up, in one line.
pub fn when(scene: &Scene) -> String {
    match scene.cues.as_slice() {
        [] => "Only when you choose it".into(),
        [only] => says(only),
        all if scene.require_all => format!("When all {} conditions match", all.len()),
        any if any.iter().any(|cue| matches!(cue, Cue::Weekly { .. } | Cue::Alert { .. } | Cue::Sensor { .. })) => {
            format!("When any of {} conditions match", any.len())
        }
        [first, rest @ ..] => format!("{} and {}", says(first), names::count(rest.len(), "other time")),
    }
}

/// Why one is on. `minute` is that of the day.
pub fn why(scene: &Scene, is_chosen: bool, minute: u16) -> String {
    if is_chosen {
        return "On, because you chose it".into();
    }
    if scene.cues.len() > 1 && scene.require_all {
        return "On while all conditions match".into();
    }
    if scene.cues.len() > 1 && scene.cues.iter().any(|cue| matches!(cue, Cue::Weekly { .. } | Cue::Alert { .. } | Cue::Sensor { .. })) {
        return "On while any condition matches".into();
    }
    let ends = scene.cues.iter().find_map(|cue| match *cue {
        Cue::Daily { from, until } | Cue::Weekly { from, until, .. }
            if (minute + DAY - from % DAY) % DAY < (until + DAY - from % DAY) % DAY =>
        {
            Some(until)
        }
        _ => None,
    });
    if let Some(until) = ends {
        return format!("On until {}", units::clock(until.into()));
    }
    // Which of them it is only shows by itself when there is one.
    match scene.cues.iter().find(|cue| !matches!(cue, Cue::Daily { .. } | Cue::Weekly { .. })) {
        Some(cue) => format!("On {}", says(cue).replacen("While", "while", 1)),
        None => "On".into(),
    }
}

/// What is different while it is on, in a few words.
pub fn what<'a>(scene: &Scene, mut profiles: impl Iterator<Item = &'a CoolingProfile>) -> String {
    let profile = scene.profile_id.as_ref().map(|id| {
        let name = profiles.find(|p| p.id == *id).map(|p| p.name.as_str());
        name.map_or("Another cooling profile".into(), |name| format!("Cooling {name}"))
    });
    let has = |is_there: bool, what: &str| is_there.then(|| what.to_string());
    let options = scene.options.values().map(|options| options.len()).sum::<usize>();
    let all = [
        profile,
        has(scene.lighting.is_some(), "its own lights"),
        has(scene.screen.is_some() || !scene.screens.is_empty(), "its own pump screen"),
        (options > 0).then(|| names::count(options, "device setting")),
    ];
    let mut text = names::list_all(&all.into_iter().flatten().collect::<Vec<_>>());
    if text.is_empty() {
        return "Nothing yet".into();
    }
    // It may begin in the middle of the list.
    if let Some(first) = text.get(..1).map(str::to_ascii_uppercase) {
        text.replace_range(..1, &first);
    }
    text
}

/// Which of several counts when they are on together. `at` is the place of the one in question.
pub fn order(scenes: &[Scene], at: usize) -> String {
    let some = |scenes: &[Scene]| names::list(&scenes.iter().map(|s| s.name.clone()).collect::<Vec<_>>());
    let (below, above) = (scenes.get(..at).unwrap_or_default(), scenes.get(at + 1..).unwrap_or_default());
    let wins = if above.len() == 1 { "wins" } else { "win" };
    match (below, above) {
        ([], []) => String::new(),
        (_, []) => format!("When several are on, this one wins over {}.", some(below)),
        ([], _) => format!("When several are on, {} {wins} over this one.", some(above)),
        _ => format!("When several are on, this one wins over {}, and {} {wins} over it.", some(below), some(above)),
    }
}

pub fn is_full(scenes: &[Scene]) -> bool {
    scenes.len() >= MAX_SCENES
}

pub fn free_id(scenes: &[Scene]) -> String {
    let highest = scenes.iter().filter_map(|s| s.id.strip_prefix("scene-")?.parse::<u32>().ok()).max().unwrap_or(0);
    format!("scene-{}", highest.saturating_add(1))
}

/// The name itself, or with a number behind it when another scene already has it.
pub fn free_name(scenes: &[Scene], name: &str) -> String {
    let is_free = |name: &String| !scenes.iter().any(|s| s.name.to_lowercase() == name.to_lowercase());
    let short: String = name.chars().take(MAX_NAME - 4).collect();
    std::iter::once(short.clone()).chain((2..).map(|i| format!("{short} {i}"))).find(is_free).unwrap_or_default()
}

/// What is wrong with a name somebody typed. `except`: the id of the scene that is being renamed.
pub fn problem_with(scenes: &[Scene], name: &str, except: Option<&str>) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        Some("Give it a name.")
    } else if name.chars().count() > MAX_NAME {
        Some("That's too long. Use up to 60 characters.")
    } else if scenes.iter().any(|s| Some(s.id.as_str()) != except && s.name.to_lowercase() == name.to_lowercase()) {
        Some("Another scene already has this name.")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use nocue_core::{config::LightingConfig, option::OptionValue};

    use super::*;

    fn scene(cues: Vec<Cue>) -> Scene {
        Scene { id: "scene-3".into(), name: "Night".into(), cues, ..Default::default() }
    }

    const NIGHT: Cue = Cue::Daily { from: 22 * 60, until: 7 * 60 + 30 };

    #[test]
    fn a_scene_says_when_it_comes_and_why_it_is_there() {
        let game = Cue::Front(r"Some Game\game.exe".into());
        assert_eq!(when(&scene(vec![])), "Only when you choose it");
        assert_eq!(when(&scene(vec![game.clone()])), "While game.exe is in front");
        assert_eq!(when(&scene(vec![NIGHT, game.clone(), Cue::Locked])), "Every day from 22:00 to 07:30 and 2 other times");
        let both = scene(vec![game, NIGHT]);
        assert_eq!(why(&both, true, 0), "On, because you chose it");
        assert_eq!(why(&both, false, 23 * 60), "On until 07:30");
        assert_eq!(why(&both, false, 7 * 60), "On until 07:30");
        assert_eq!(why(&both, false, 12 * 60), "On while game.exe is in front");
        assert_eq!(why(&scene(vec![]), false, 12 * 60), "On");
    }

    #[test]
    fn a_scene_says_what_it_changes() {
        let quiet = CoolingProfile { id: "quiet".into(), name: "Quiet".into(), ..Default::default() };
        let mut scene = scene(vec![]);
        assert_eq!(what(&scene, std::iter::empty()), "Nothing yet");
        scene.lighting = Some(LightingConfig::default());
        assert_eq!(what(&scene, std::iter::empty()), "Its own lights");
        scene.profile_id = Some("quiet".into());
        scene.options.insert("mouse".into(), [("snap".to_string(), OptionValue::Number(1))].into());
        assert_eq!(what(&scene, [&quiet].into_iter()), "Cooling Quiet, its own lights and 1 device setting");
        assert_eq!(what(&Scene { lighting: None, options: Default::default(), ..scene }, std::iter::empty()), "Another cooling profile");
    }

    #[test]
    fn the_order_says_who_wins() {
        let all = ["Night", "Game", "Film"].map(|name| Scene { name: name.into(), ..Default::default() });
        assert_eq!(order(&all[..1], 0), "");
        assert_eq!(order(&all, 0), "When several are on, Game and Film win over this one.");
        assert_eq!(order(&all, 1), "When several are on, this one wins over Night, and Film wins over it.");
        assert_eq!(order(&all, 2), "When several are on, this one wins over Night and Game.");
        assert_eq!(order(&[], 3), "");
    }

    #[test]
    fn new_ones_have_names_of_their_own() {
        let all = [scene(vec![])];
        assert_eq!((free_id(&all), free_id(&[])), ("scene-4".into(), "scene-1".into()));
        assert_eq!((free_name(&all, "night"), free_name(&all, "Game")), ("night 2".into(), "Game".into()));
        assert!(free_name(&all, &"x".repeat(200)).chars().count() <= MAX_NAME);
        for (name, except, is_fine) in [("Night", None, false), (" ", None, false), ("night ", Some("scene-3"), true), ("Game", None, true)]
        {
            assert_eq!(problem_with(&all, name, except).is_none(), is_fine, "{name}");
        }
        assert!(problem_with(&all, &"x".repeat(MAX_NAME + 1), None).is_some());
    }
}
