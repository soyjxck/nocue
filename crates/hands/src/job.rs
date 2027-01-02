// SPDX-License-Identifier: GPL-3.0-or-later
use std::{collections::BTreeMap, path::Path};

use nocue_core::key::{KeyJobs, Press};
use serde::{Deserialize, Serialize};

use crate::{scan::code, storage};

/// By device id and then key id. A missing job leaves the usual function in place.
pub type Jobs = BTreeMap<String, BTreeMap<String, Job>>;

/// The stored jobs, including scenes that are currently unknown to the app.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Bindings {
    pub usual: Jobs,
    pub scenes: BTreeMap<String, Jobs>,
}

impl Bindings {
    /// As they are in keys.json, or in a backup. Whatever is damaged, unknown or too much is left out.
    pub fn from_json(json: &[u8]) -> Self {
        storage::decode(json).unwrap_or_default()
    }

    /// Last scene on top. Usual cancels an inherited assignment completely,
    /// so the device can do its work or the app can use KeyNews::usual.
    pub fn effective(&self, active: &[String]) -> (Jobs, KeyJobs) {
        let mut jobs = self.usual.clone();
        for layer in active.iter().filter_map(|id| self.scenes.get(id)) {
            for (device, keys) in layer {
                jobs.entry(device.clone()).or_default().extend(keys.clone());
            }
        }
        jobs.retain(|_, keys| {
            keys.retain(|_, job| *job != Job::Usual && !matches!(job, Job::Open(path) if foreign_file(path)));
            !keys.is_empty()
        });
        let ids = jobs.iter().map(|(device, keys)| (device.clone(), keys.keys().cloned().collect())).collect();
        (jobs, ids)
    }
}

/// The app handles these in order. A held scene is distinct from a manual choice.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SceneAction {
    Choose(String),
    Hold { id: String, active: bool },
}

pub const MAX_JOBS: usize = 512;
pub const MAX_ID_BYTES: usize = 256;
pub const MAX_STEPS: usize = 256;
pub const MAX_REPEATS: u8 = 100;
pub const MAX_MOVEMENT: i16 = 2048;
pub const MAX_PAUSE_MS: u32 = 60_000;
pub const MAX_TOTAL_PAUSE_MS: u32 = 300_000;
pub const MAX_TEXT_UNITS: usize = 4096;
pub const MAX_COMBINATION: usize = 8;
pub const MAX_TARGET_BYTES: usize = 4096;
pub const MAX_SCENES_PER_KEY: usize = 64;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Job {
    /// Override a lower layer with the device's original behaviour.
    Usual,
    /// Suppress the usual key.
    Nothing,
    Press(Press),
    /// Held together until release, in the order given, released in reverse.
    Combination(Vec<Press>),
    Text(String),
    Macro {
        steps: Vec<Step>,
        play: Play,
    },
    /// An absolute path or an HTTP(S) address. Never a command line.
    Open(String),
    /// The id of a built-in or user profile.
    Profile(String),
    Lights(bool),
    Scene(String),
    CycleScenes(Vec<String>),
    HoldScene(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Play {
    Once,
    /// Total passes, including the first.
    Repeat(u8),
    WhileHeld,
    UntilPressedAgain,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Step {
    /// A single click.
    Press(Press),
    Down(Press),
    Up(Press),
    Combination(Vec<Press>),
    Text(String),
    /// Milliseconds.
    Pause(u32),
    /// Relative Windows mouse counts. Positive is right and down.
    Move {
        x: i16,
        y: i16,
    },
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= MAX_ID_BYTES && !id.chars().any(char::is_control)
}

fn web(target: &str) -> bool {
    let Some((scheme, rest)) = target.split_once("://") else { return false };
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && !rest.starts_with(['/', '?', '#'])
        && !rest.is_empty()
        && !rest.contains(['\\', '"'])
        && !rest.chars().any(char::is_whitespace)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Target<'a> {
    Web,
    Program,
    File(&'a str),
}

// Keep assignments from a backup intact on the other OS, but neither claim
// their keys nor offer these paths to the local launcher.
fn foreign_file(target: &str) -> bool {
    if target.len() > MAX_TARGET_BYTES || target.chars().any(char::is_control) || target.contains('"') || target.ends_with(['.', ' ']) {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let drive = matches!(target.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]);
        let unc = target.strip_prefix(r"\\").is_some_and(|path| path.split('\\').filter(|piece| !piece.is_empty()).count() >= 2);
        (drive || unc) && !target.ends_with(['\\', '/'])
    }
    #[cfg(windows)]
    {
        target.starts_with('/') && !target.starts_with("//") && !target.ends_with('/')
    }
}

pub(crate) fn target_kind(target: &str) -> Option<Target<'_>> {
    if target.len() > MAX_TARGET_BYTES || target.chars().any(char::is_control) || target.contains('"') {
        return None;
    }
    if web(target) {
        return Some(Target::Web);
    }
    let path = Path::new(target);
    if !path.is_absolute() || target.ends_with(['.', ' ']) {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    // The Windows file association query takes a dotted extension, never a path.
    let ext = name.rfind('.').map_or("", |at| &name[at..]);
    if ext.eq_ignore_ascii_case(".exe") || ext.eq_ignore_ascii_case(".com") { Some(Target::Program) } else { Some(Target::File(ext)) }
}

fn supported(p: Press) -> Result<(), &'static str> {
    code(p).map(|_| ()).ok_or("Choose a supported keyboard or media key.")
}

fn check_chord(held: &[Press], keys: &[Press]) -> Result<(), &'static str> {
    let has = |usage| held.contains(&Press::Key(usage)) || keys.contains(&Press::Key(usage));
    if ((has(0xe3) || has(0xe7)) && has(15)) || ((has(0xe0) || has(0xe4)) && (has(0xe2) || has(0xe6)) && has(76)) {
        return Err("Windows reserves Win+L and Ctrl+Alt+Delete.");
    }
    Ok(())
}

fn combination(keys: &[Press]) -> Result<(), &'static str> {
    if keys.is_empty() || keys.len() > MAX_COMBINATION {
        return Err("Choose between one and eight keys for a combination.");
    }
    for (i, &key) in keys.iter().enumerate() {
        supported(key)?;
        if keys[..i].iter().any(|&previous| code(previous) == code(key)) {
            return Err("Use a key only once in a combination.");
        }
    }
    check_chord(&[], keys)
}

fn text(value: &str, units: &mut usize) -> Result<(), &'static str> {
    *units = units.saturating_add(value.encode_utf16().count());
    if value.is_empty() || value.contains('\0') || *units > MAX_TEXT_UNITS {
        return Err("Enter some text, up to 4096 UTF-16 units in all.");
    }
    Ok(())
}

fn steps(steps: &[Step], play: Play) -> Result<(), &'static str> {
    let passes = match play {
        Play::Repeat(n @ 2..=MAX_REPEATS) => u32::from(n),
        Play::Repeat(_) => return Err("Repeat between 2 and 100 times."),
        _ => 1,
    };
    if steps.is_empty() || steps.len() > MAX_STEPS {
        return Err("Use between one and 256 steps.");
    }
    let mut down = Vec::new();
    let mut total = 0u32;
    let mut units = 0;
    for step in steps {
        match *step {
            Step::Press(key) => {
                supported(key)?;
                check_chord(&down, &[key])?;
            }
            Step::Combination(ref keys) => {
                combination(keys)?;
                check_chord(&down, keys)?;
            }
            Step::Text(ref value) => text(value, &mut units)?,
            Step::Move { x, y } => {
                if (x == 0 && y == 0) || [x, y].iter().any(|n| !(-MAX_MOVEMENT..=MAX_MOVEMENT).contains(n)) {
                    return Err("Move 1 to 2048 units in either direction.");
                }
            }
            Step::Pause(ms) => {
                total = total.saturating_add(ms.saturating_mul(passes));
                if ms > MAX_PAUSE_MS || total > MAX_TOTAL_PAUSE_MS {
                    return Err("Allow at most a minute per pause and five minutes in all.");
                }
            }
            Step::Down(key) => {
                supported(key)?;
                check_chord(&down, &[key])?;
                if down.iter().any(|&p| code(p) == code(key)) {
                    return Err("Release a key before holding it again.");
                }
                down.push(key);
            }
            Step::Up(key) => {
                let Some(i) = down.iter().position(|&p| p == key) else {
                    return Err("Hold a key first before releasing it.");
                };
                down.remove(i);
            }
        }
    }
    // Any remaining Down steps are released at the end of every pass.
    Ok(())
}

impl Job {
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Job::Usual | Job::Nothing | Job::Lights(_) => Ok(()),
            Job::Press(key) => supported(*key),
            Job::Combination(keys) => combination(keys),
            Job::Text(value) => text(value, &mut 0),
            Job::Macro { steps: actions, play } => steps(actions, *play),
            Job::Profile(id) if valid_id(id) => Ok(()),
            Job::Profile(_) => Err("Choose a cooling profile."),
            Job::Open(target) if foreign_file(target) => Ok(()),
            Job::Open(target) => target_kind(target).map(|_| ()).ok_or("Choose a full file path or an http or https address."),
            Job::Scene(id) | Job::HoldScene(id) if valid_id(id) => Ok(()),
            Job::CycleScenes(ids)
                if !ids.is_empty()
                    && ids.len() <= MAX_SCENES_PER_KEY
                    && ids.iter().enumerate().all(|(i, id)| valid_id(id) && !ids[..i].contains(id)) =>
            {
                Ok(())
            }
            Job::Scene(_) | Job::HoldScene(_) | Job::CycleScenes(_) => Err("Choose one to 64 different scenes."),
        }
    }
}
