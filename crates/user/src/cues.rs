// SPDX-License-Identifier: GPL-3.0-or-later
//! From scenes to what has to be watched for them, and back. And how to name a program in a cue.
use nocue_core::scene::{Cue, Scene, is_meant};

use crate::look::file_name;

/// What has to be watched for these scenes, each thing once. Not the time of day: that is the service's business.
pub(crate) fn wanted(scenes: &[Scene]) -> Vec<Cue> {
    let mut all = Vec::new();
    for cue in scenes.iter().flat_map(|scene| &scene.cues) {
        if !matches!(cue, Cue::Daily { .. }) && !all.contains(cue) {
            all.push(cue.clone());
        }
    }
    all
}

/// Whether one of these cues brings up this scene.
pub(crate) fn is_brought_up(scene: &Scene, met: &[Cue]) -> bool {
    scene.cues.iter().any(|cue| met.contains(cue))
}

/// Names that many programs have. They need the folder with them, or a scene for one game comes up in another.
const COMMON_FILES: [&str; 42] = [
    "app",
    "application",
    "bootstrapper",
    "client",
    "default",
    "demo",
    "electron",
    "engine",
    "game",
    "gameclient",
    "gamelauncher",
    "index",
    "java",
    "javaw",
    "launch",
    "launcher",
    "loader",
    "love",
    "main",
    "node",
    "nw",
    "patcher",
    "play",
    "player",
    "program",
    "project",
    "python",
    "pythonw",
    "run",
    "server",
    "setup",
    "shipping",
    "start",
    "startgame",
    "starter",
    "steam_api",
    "test",
    "unity",
    "update",
    "updater",
    "viewer",
    "win",
];
/// Folders that say nothing about the program in them.
const COMMON_FOLDERS: [&str; 24] = [
    "app",
    "application",
    "bin",
    "bin32",
    "bin64",
    "binaries",
    "build",
    "client",
    "content",
    "current",
    "data",
    "debug",
    "dist",
    "engine",
    "exe",
    "game",
    "launcher",
    "live",
    "program",
    "release",
    "retail",
    "system",
    "win32",
    "win64",
];

/// Without what only says how it was built: `Game-Win64-Shipping.exe` is as common as `game.exe`.
fn plain(name: &str) -> String {
    let mut name = name.to_lowercase();
    if let Some(stem) = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".com")) {
        name = stem.into();
    }
    for ending in ["shipping", "win64", "wingdk", "win32", "x64", "x86", "64", "32"] {
        if let Some(rest) = name.strip_suffix(ending).map(|rest| rest.trim_end_matches(['-', '_', ' ', '.']))
            && !rest.is_empty()
        {
            name = rest.into();
        }
    }
    name
}

/// `1.0.42`, `app-1.0.42`, `x64`: also different after the next update.
fn says_nothing(folder: &str) -> bool {
    let folder = folder.to_lowercase();
    let is_version = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '_' | '-'));
    COMMON_FOLDERS.contains(&folder.as_str())
        || is_version(folder.trim_start_matches("app-").trim_start_matches('v'))
        || matches!(folder.as_str(), "x64" | "x86" | "_retail_" | "win")
}

/// The shortest name for this program in a cue that means no other: `game.exe`, or `Some Game\bin\launcher.exe` if its own name is a common one.
/// `others` are the paths of other programs that are known.
pub fn cue_for<'a>(path: &str, others: impl IntoIterator<Item = &'a str>) -> String {
    let path = path.trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\\'));
    let same = |other: &str| other.to_lowercase() == path.to_lowercase();
    let others: Vec<&str> = others.into_iter().filter(|other| !same(other)).collect();
    let mut start = path.len().saturating_sub(file_name(path).len());
    let mut is_clear = !COMMON_FILES.contains(&plain(file_name(path)).as_str());
    loop {
        let cue = path.get(start..).unwrap_or(path);
        if start == 0 || is_clear && !others.iter().any(|other| is_meant(cue, other)) {
            return cue.into();
        }
        // One folder more.
        let above = path.get(..start.saturating_sub(1)).unwrap_or_default();
        let folder = file_name(above);
        start = above.len().saturating_sub(folder.len());
        is_clear |= !says_nothing(folder);
    }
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
        let up = |met: &[Cue]| scenes.iter().filter(|s| is_brought_up(s, met)).map(|s| s.id.as_str()).collect::<Vec<_>>().join(" ");
        assert_eq!([up(&[]), up(&[game()]), up(&[Cue::Dark, Cue::Locked]), up(&[Cue::Running("game.exe".into())])], ["", "a c", "a c", ""]);
    }

    #[test]
    fn a_program_is_named_as_briefly_as_possible() {
        for (path, cue) in [
            (r"C:\Games\Hollow Knight\hollow_knight.exe", "hollow_knight.exe"),
            (r"C:\Games\Some Game\launcher.exe", r"Some Game\launcher.exe"),
            (r"C:\Games\Some Game\Binaries\Win64\Game-Win64-Shipping.exe", r"Some Game\Binaries\Win64\Game-Win64-Shipping.exe"),
            (r"C:\Games\Some Game\Binaries\Win64\SomeGame-Win64-Shipping.exe", "SomeGame-Win64-Shipping.exe"),
            (r"C:\Games\Some Game\1.0.42\client.exe", r"Some Game\1.0.42\client.exe"),
            (r"C:\Program Files\Java\bin\javaw.exe", r"Java\bin\javaw.exe"),
            (r#""C:\Games\Other\other.exe""#, "other.exe"),
            (r"C:\game.exe", r"C:\game.exe"),
            ("game.exe", "game.exe"),
            ("", ""),
        ] {
            assert_eq!(cue_for(path, []), cue, "{path}");
        }
    }

    #[test]
    fn a_name_that_somebody_else_has_too_gets_its_folder() {
        let others =
            [r"C:\Games\One\bin\rocket.exe", r"D:\Two\bin\Rocket.exe", r"c:\games\three\bin\rocket.exe", r"C:\Windows\explorer.exe"];
        assert_eq!(cue_for(others[0], others), r"One\bin\rocket.exe");
        assert_eq!(cue_for(r"C:\Games\Three\bin\rocket.exe", others), r"Three\bin\rocket.exe", "it isn't another one of itself");
        assert_eq!(cue_for(r"E:\Games\One\bin\rocket.exe", others), r"E:\Games\One\bin\rocket.exe");
        assert_eq!(cue_for(others[3], others), "explorer.exe");
    }

    #[test]
    fn a_cue_always_means_its_program_and_no_other_that_is_known() {
        let parts = ["C:", "Games", "bin", "Some Game", "über", "x64", "game.exe", "launcher.exe", "Über.exe", "a"];
        let mut seed = 7u32;
        let mut next = |most: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % most
        };
        for _ in 0..2000 {
            let mut path = |parts: &[&str]| (0..1 + next(5)).map(|_| parts[next(parts.len())]).collect::<Vec<_>>().join("\\");
            let all: Vec<String> = (0..6).map(|_| path(&parts)).collect();
            let cue = cue_for(&all[0], all.iter().map(String::as_str));
            assert!(is_meant(&cue, &all[0]), "{cue} for {}", all[0]);
            for other in all.iter().filter(|other| other.to_lowercase() != all[0].to_lowercase()) {
                // Only when the whole path is the end of another one, there is no way to tell them apart.
                assert!(!is_meant(&cue, other) || is_meant(&all[0], other), "{cue} for {} also means {other}", all[0]);
            }
        }
    }
}
