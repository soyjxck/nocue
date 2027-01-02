// SPDX-License-Identifier: GPL-3.0-or-later
//! Brings back what is in a backup, all of it or nothing.
//!
//! Pictures come first, because nobody sees them until a screen shows them. Then the keys, and at the very end the settings in one request. So
//! until then everything can be taken back, and after that there is nothing left that could go wrong.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use nocue_core::{
    config::{ConfigRules, CoolingProfile, DeviceConfig, FanGroup, NoCueConfig, ScreenConfig},
    ipc::{RESTORE_CONFLICT, Request, Response, ServiceClient},
    limit::Stop,
    scene::Scene,
};
use nocue_engine::Rules;
use nocue_hands::Bindings;

use super::{Backup, ODD_ANSWER, Picture, STOPPED, is_there, library, picture, settings};
use crate::user::{KEYS_UNREADABLE, Shared};

/// What to bring back. Whatever is not named stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Parts {
    /// The profiles, which of them is in use, the groups of fans, and the critical temperature.
    pub cooling: bool,
    pub lighting: bool,
    pub screens: bool,
    /// The names of devices and of their parts, and their options. Never whether noCUE may control a cooler.
    pub devices: bool,
    pub scenes: bool,
    /// Such as the unit of temperatures.
    pub general: bool,
    /// All of them. Those on the screens and in the scenes that are brought back come along in any case.
    pub pictures: bool,
    pub keys: bool,
}

impl Parts {
    pub const ALL: Self =
        Self { cooling: true, lighting: true, screens: true, devices: true, scenes: true, general: true, pictures: true, keys: true };

    const fn has_settings(self) -> bool {
        self.cooling || self.lighting || self.screens || self.devices || self.scenes || self.general
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    /// So many are new in the library. The others were still there.
    pub pictures: usize,
    /// What could not be brought back, for the user.
    pub problems: Vec<String>,
}

/// After so many pictures in a row that were refused for the same reason, nobody asks for the others.
const ENOUGH_REFUSALS: usize = 3;
/// For the service to be there again after a lost answer.
const LOST_FOR: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 5000 });

pub(crate) fn restore(
    shared: &Shared,
    backup: &Backup,
    parts: Parts,
    stop: &Stop,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Restored, String> {
    checked(shared, backup, parts, None, stop, progress)
}

pub(super) fn checked(
    shared: &Shared,
    backup: &Backup,
    parts: Parts,
    reviewed: Option<(&NoCueConfig, Option<&Bindings>)>,
    stop: &Stop,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Restored, String> {
    let client = &*shared.client;
    let migration = backup.is_migration() && parts == backup.review_parts(parts.keys);
    let expected = if let Some((config, _)) = reviewed {
        if settings(client)? != *config {
            return Err(RESTORE_CONFLICT.into());
        }
        if migration {
            // The converter adds scenes to a fresh copy. Never import a missing curve or switch
            // the selected scene because an older file happens to name different ones.
            let missing_selection = config.scene.id.as_ref().is_some_and(|id| !backup.settings.scenes.iter().any(|s| &s.id == id));
            let missing_profile = backup.settings.scenes.iter().filter_map(|s| s.profile_id.as_ref()).any(|id| {
                backup.settings.cooling.profiles.iter().any(|p| &p.id == id) && !config.cooling.profiles.iter().any(|p| &p.id == id)
            });
            // A reused profile ID can hide a changed pump curve or a new fan override.
            // Only explicit XML matches need to keep the rules reviewed during conversion.
            if missing_selection || missing_profile || !matches_cooling(backup, config) {
                return Err("A scene or cooling profile has changed. Convert the profile again with a fresh backup.".into());
            }
        }
        Some(Rules.to_json(config).into_bytes())
    } else {
        None
    };
    let mut added = Vec::new();
    let mut old_keys = None;
    let attempt = || {
        let mut restored = Restored::default();
        let given = with_pictures(client, backup, parts, stop, progress, &mut added, &mut restored)?;
        if stop.is_requested() {
            return Err(STOPPED.into());
        }
        if parts.keys
            && let Some(jobs) = &backup.keys
        {
            let keys = shared.keys.get().ok_or(KEYS_UNREADABLE)?;
            let old = keys.jobs();
            let seen = match reviewed {
                Some((_, seen)) => seen.ok_or(KEYS_UNREADABLE)?,
                None => &old,
            };
            keys.replace_if_unchanged(seen, jobs.clone())?;
            old_keys = Some(old);
        }
        if parts.has_settings() {
            let before = match reviewed {
                Some((config, _)) => config.clone(),
                None => settings(client)?,
            };
            let config =
                if migration && reviewed.is_some() { NoCueConfig { scenes: given.scenes, ..before } } else { merged(before, given, parts) };
            replace_settings(client, config, expected)?;
        }
        restored.pictures = added.len();
        Ok(restored)
    };
    let mut failure = match attempt() {
        Ok(done) => return Ok(done),
        Err(reason) => reason,
    };
    // A later edit must survive even if the service refused this restore.
    if let (Some(keys), Some(old), Some(imported)) = (shared.keys.get(), old_keys, &backup.keys)
        && let Err(reason) = keys.replace_if_unchanged(imported, (*old).clone())
    {
        failure = format!("{failure} Check your key assignments. {reason}");
    }
    for id in added {
        let discard = if reviewed.is_some() { Request::DiscardMedia { id } } else { Request::DeleteMedia { id } };
        let _ = client.call(discard, None);
    }
    Err(failure)
}

/// The settings of the backup with the ids that its pictures have now.
fn with_pictures(
    client: &dyn ServiceClient,
    backup: &Backup,
    parts: Parts,
    stop: &Stop,
    progress: &mut dyn FnMut(usize, usize),
    added: &mut Vec<String>,
    restored: &mut Restored,
) -> Result<NoCueConfig, String> {
    let mut given = backup.settings.clone();
    let mut shown = BTreeSet::new();
    if parts.screens {
        screens_of(&mut given).for_each(|screen| each_picture(screen, &mut |id| shown.extend(id.clone())));
    }
    if parts.scenes {
        given.scenes.iter_mut().flat_map(screens_of_scene).for_each(|screen| each_picture(screen, &mut |id| shown.extend(id.clone())));
    }
    let wanted: Vec<&Picture> = backup.pictures.iter().filter(|picture| parts.pictures || shown.contains(&picture.id)).collect();
    // Nobody asks the library when it isn't about pictures.
    let there = if wanted.is_empty() && shown.is_empty() { Vec::new() } else { library(client)? };
    let mut ids: BTreeMap<String, String> = there.iter().map(|item| (item.id.clone(), item.id.clone())).collect();
    // The last reason, and how often it was the same in a row.
    let (mut refused, mut skipped) = ((String::new(), 0), 0);
    for (done, wanted_picture) in wanted.iter().enumerate() {
        progress(done, wanted.len());
        if stop.is_requested() {
            return Err(STOPPED.into());
        }
        let Picture { id, name, bytes, .. } = wanted_picture;
        // An id is given out only once, so this is the very same picture.
        if there.iter().any(|item| item.id == *id && item.bytes == *bytes) {
            continue;
        }
        ids.remove(id);
        let is_hopeless = refused.1 >= ENOUGH_REFUSALS;
        // Brought back before, perhaps, or added again by hand.
        let alike: Vec<_> = there.iter().filter(|item| item.name == *name && item.bytes == *bytes).collect();
        if is_hopeless && alike.is_empty() {
            skipped += 1;
            continue;
        }
        let content = backup.read(wanted_picture)?;
        if let Some(twin) = alike.into_iter().find(|item| picture(client, &item.id).is_ok_and(|other| other == content)) {
            ids.insert(id.clone(), twin.id.clone());
            continue;
        }
        if is_hopeless {
            skipped += 1;
            continue;
        }
        match client.call(Request::AddMedia { name: name.clone() }, Some(content)) {
            Ok((Response::Added(item), _)) => {
                added.push(item.id.clone());
                ids.insert(id.clone(), item.id);
                refused.1 = 0;
            }
            Ok(_) => return Err(ODD_ANSWER.into()),
            Err(reason) if !is_there(client) => return Err(reason),
            Err(reason) => {
                restored.problems.push(format!("The picture \"{name}\" is missing now. {reason}"));
                refused = (reason.clone(), if refused.0 == reason { refused.1 + 1 } else { 1 });
            }
        }
    }
    if skipped > 0 {
        restored.problems.push(format!("{skipped} more pictures are missing now, for the same reason."));
    }
    progress(wanted.len(), wanted.len());
    // A picture that nobody has any more is better not shown than looked for.
    let mut follow = |id: &mut Option<String>| *id = id.as_ref().and_then(|id| ids.get(id).cloned());
    screens_of(&mut given).for_each(|screen| each_picture(screen, &mut follow));
    given.scenes.iter_mut().flat_map(screens_of_scene).for_each(|screen| each_picture(screen, &mut follow));
    Ok(given)
}

fn matches_cooling(backup: &Backup, current: &NoCueConfig) -> bool {
    backup.matched_cooling.iter().all(|scene| {
        let Some(id) = backup.settings.scenes.iter().find(|s| &s.id == scene).and_then(|s| s.profile_id.as_ref()) else {
            return false;
        };
        let saved = backup.settings.cooling.profiles.iter().find(|p| &p.id == id);
        let live = current.cooling.profiles.iter().find(|p| &p.id == id);
        saved.zip(live).is_some_and(|(a, b)| a.pump == b.pump && a.fans == b.fans && a.groups == b.groups && a.overrides == b.overrides)
    })
}

fn screens_of(config: &mut NoCueConfig) -> impl Iterator<Item = &mut ScreenConfig> {
    config.screens.values_mut().chain([&mut config.screen])
}

fn screens_of_scene(scene: &mut Scene) -> impl Iterator<Item = &mut ScreenConfig> {
    scene.screens.values_mut().chain(&mut scene.screen)
}

/// Everywhere where a screen can name a picture.
fn each_picture(screen: &mut ScreenConfig, see: &mut dyn FnMut(&mut Option<String>)) {
    see(&mut screen.media_id);
    see(&mut screen.design.background.media_id);
    for slide in &mut screen.slides {
        each_picture(&mut slide.screen, see);
    }
}

/// `now` with these parts of `given`.
fn merged(now: NoCueConfig, given: NoCueConfig, parts: Parts) -> NoCueConfig {
    fn either<T>(is_given: bool, given: T, now: T) -> T {
        if is_given { given } else { now }
    }
    // Wherever the scenes come from, the profiles that they need come along.
    let groups = either(parts.cooling, &given.groups, &now.groups).clone();
    let needed = profiles_of_scenes(if parts.scenes { &given } else { &now }, &groups);
    let mut cooling = either(parts.cooling, given.cooling, now.cooling);
    for profile in needed {
        if !cooling.profiles.iter().any(|other| other.id == profile.id) {
            cooling.profiles.push(profile);
        }
    }
    NoCueConfig {
        version: now.version,
        cooling,
        lighting: either(parts.lighting, given.lighting, now.lighting),
        screen: either(parts.screens, given.screen, now.screen),
        screens: either(parts.screens, given.screens, now.screens),
        devices: either(parts.devices, given.devices, now.devices),
        general: either(parts.general, given.general, now.general),
        groups,
        scenes: either(parts.scenes, given.scenes, now.scenes),
        scene: either(parts.scenes, given.scene, now.scene),
    }
}

/// The profiles that the scenes among these settings follow, so that they do the same where there are other groups of fans.
fn profiles_of_scenes(from: &NoCueConfig, groups: &[FanGroup]) -> Vec<CoolingProfile> {
    let has_groups = from.groups == groups;
    let from = from.clone().with_group_rules();
    let ids = from.scenes.iter().filter_map(|scene| scene.profile_id.as_ref());
    let profiles = ids.filter_map(|id| from.cooling.profiles.iter().find(|profile| profile.id == *id)).cloned();
    let on_its_own = |mut profile: CoolingProfile| {
        let of_groups = std::mem::take(&mut profile.of_groups);
        if !has_groups {
            // A rule for a group that isn't there would be lost. So each of its fans gets it.
            of_groups.into_iter().for_each(|(fan, rule)| _ = profile.overrides.entry(fan).or_insert(rule));
            profile.groups.clear();
        }
        profile
    };
    profiles.map(on_its_own).collect()
}

fn replace_settings(client: &dyn ServiceClient, config: NoCueConfig, expected: Option<Vec<u8>>) -> Result<(), String> {
    let request = if expected.is_some() { Request::RestoreIfUnchanged(config.clone()) } else { Request::Restore(config.clone()) };
    let reason = match client.call(request, expected) {
        Ok((Response::Config(_), _)) => return Ok(()),
        Ok(_) => return Err(ODD_ANSWER.into()),
        Err(reason) if reason == RESTORE_CONFLICT => return Err(reason),
        Err(reason) => reason,
    };
    // If only the answer was lost, everything is as it should be. Then nothing must be taken back.
    let pause = LOST_FOR / 20;
    let now = (0..20).find_map(|_| {
        settings(client).ok().or_else(|| {
            std::thread::sleep(pause);
            None
        })
    });
    // Whether noCUE may control a cooler is the only thing that the service doesn't take from here.
    let known = |config: NoCueConfig| {
        let mut config = Rules.normalize(config);
        config.devices.retain(|_, device| {
            device.control = None;
            *device != DeviceConfig::default()
        });
        config
    };
    if now.is_some_and(|now| known(now) == known(config)) { Ok(()) } else { Err(reason) }
}
