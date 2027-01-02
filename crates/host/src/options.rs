// SPDX-License-Identifier: GPL-3.0-or-later
//! Tells a device what the user has changed in its settings while it is open, and the settings what the user has changed at the device.
use crate::{SECOND, lock, telemetry::Hub};
use nocue_core::{
    device::Device,
    limit::{Limit, Stop},
    option::{DeviceOption, OptionValue, Options},
    state::{Alert, AlertLevel},
};
use std::{collections::BTreeMap, time::Duration};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(crate) struct Change {
    /// It has to be opened again, because the change decides what it consists of.
    pub reopens: bool,
    /// For the log.
    pub problems: Vec<String>,
}

/// Each open handle owns only its own options. In particular, a mouse may list no settings on its battery handle.
#[derive(Default)]
pub(crate) struct Tracker {
    wanted: Options,
    pending: BTreeMap<String, Pending>,
}

struct Pending {
    before: Option<OptionValue>,
    due: Option<Duration>,
    failures: u8,
    missing: u8,
    problem: Option<String>,
}

impl Pending {
    fn ready(&self, now: Duration) -> bool {
        self.due.is_some_and(|due| now >= due)
    }
}

// Calibration and grants of access belong to a particular user action, never to a background retry.
fn repeatable(id: &str) -> bool {
    !matches!(id, "surface.calibration" | "scuf.control" | "nexus.touch")
}

impl Tracker {
    /// The family has already applied these while opening the device.
    pub fn new(wanted: Options) -> Self {
        Self { wanted, ..Default::default() }
    }

    pub fn opening(&mut self) -> &Options {
        self.pending.clear();
        &self.wanted
    }

    pub fn due(&self, wanted: &Options, now: Duration) -> bool {
        self.wanted != *wanted || self.pending.values().any(|pending| pending.ready(now))
    }

    pub fn problem(&self) -> Option<String> {
        self.pending.values().find_map(|pending| pending.problem.clone())
    }

    /// Keep failures visible on the device page without making the device ineligible for its scene.
    /// Marking it disconnected or broken would turn the scene option off and on again every refresh.
    pub fn report(&self, hub: &Hub, id: &str, job: &'static str) {
        hub.alert_of(id, job, self.problem().map(|message| Alert::new("device-setting", AlertLevel::Info, message)));
    }

    pub fn live(&mut self, device: &dyn Device, wanted: Options, hub: &Hub, job: &'static str, stop: &Stop) -> Option<Change> {
        let now = hub.clock.now();
        if !self.due(&wanted, now) {
            return None;
        }
        let change = self.apply(device, wanted, now, &Limit::new(SECOND, stop));
        for problem in &change.problems {
            hub.log.problem(&format!("{} - {problem}", device.identity().name));
        }
        self.report(hub, &device.identity().id, job);
        Some(change)
    }

    pub fn follow<T: Device + ?Sized>(&mut self, device: &T, wanted: Options, now: Duration, limit: &Limit) -> Option<Change> {
        self.due(&wanted, now).then(|| self.apply(device, wanted, now, limit))
    }

    fn apply<T: Device + ?Sized>(&mut self, device: &T, wanted: Options, now: Duration, limit: &Limit) -> Change {
        // Editing one setting must not reset the retry budget of a different one. Removing a setting is an edit too.
        let added = wanted.keys().filter(|id| !self.wanted.contains_key(*id));
        for id in self.wanted.keys().chain(added) {
            let before = self.wanted.get(id);
            if before != wanted.get(id) {
                self.pending
                    .insert(id.clone(), Pending { before: before.cloned(), due: Some(now), failures: 0, missing: 0, problem: None });
            }
        }
        self.wanted = wanted;
        let mut change = Change::default();
        let mut waiting = std::mem::take(&mut self.pending);
        // Preserve the order specified by the driver. Some settings depend on others.
        for option in device.options() {
            let Some(mut pending) = waiting.remove(&option.id) else { continue };
            if !pending.ready(now) {
                self.pending.insert(option.id, pending);
                continue;
            }
            let fits = |value: &&OptionValue| option.kind.fits(value);
            let before = pending.before.as_ref().filter(fits).unwrap_or(&option.usual);
            let value = self.wanted.get(&option.id).filter(fits).unwrap_or(&option.usual);
            // A missed acknowledgement may still have applied the setting.
            if value == before || *value == option.value {
                continue;
            }
            if option.reopens {
                change.reopens = true;
            } else if let Err(e) = limit.check().and_then(|()| device.set_option(&option.id, value, limit)) {
                change.problems.push(format!("Changing \"{}\" {:?} - {e}", option.name, e.fault));
                pending.failures = pending.failures.saturating_add(1);
                pending.problem = Some(format!("Could not change {}. {e}", option.name));
                // Even a failed confirmation may have written nonvolatile memory. At most four attempts per edit.
                pending.due = match pending.failures {
                    1..=3 if repeatable(&option.id) => Some(now.saturating_add(SECOND * (30_u32 << (pending.failures - 1)))),
                    _ => None,
                };
                self.pending.insert(option.id, pending);
            }
        }
        // A sleeping device may temporarily omit an option. Check its cached list again without writing or logging
        // a failure for another handle's settings. Keep a finite window for old or unknown ids from backups.
        for (id, mut pending) in waiting {
            if pending.ready(now) {
                if !repeatable(&id) {
                    continue;
                }
                if pending.missing < 8 {
                    pending.due = Some(now.saturating_add(SECOND * (1_u32 << pending.missing).min(30)));
                    pending.missing += 1;
                } else if self.wanted.contains_key(&id) {
                    // Long sleeps cost no extra polling. A newly advertised option wakes this edit in notice().
                    pending.due = None;
                } else {
                    continue;
                }
            }
            self.pending.insert(id, pending);
        }
        change
    }

    /// A button on the device supersedes even a failed edit that is still waiting for a retry.
    pub fn notice(&mut self, hub: &Hub, id: &str, job: &'static str, shown: &mut Vec<DeviceOption>, now: Vec<DeviceOption>) {
        if *shown == now {
            return;
        }
        let mut cancelled = false;
        for option in &now {
            let old = shown.iter().find(|old| old.id == option.id);
            if old.is_none()
                && let Some(pending) = self.pending.get_mut(&option.id)
                && pending.missing > 0
                && pending.failures < 4
            {
                pending.due = Some(Duration::ZERO);
                pending.missing = 0;
            }
            if old.is_some_and(|old| old.value != option.value) {
                // A new app edit may already be waiting for this pass. Do not queue an older device value over it.
                let settings = lock(&hub.settings).config.clone();
                let wanted = settings.devices.get(id).and_then(|device| device.options.get(&option.id));
                if wanted != self.wanted.get(&option.id) {
                    continue;
                }
                cancelled |= self.pending.remove(&option.id).is_some();
                if wanted != Some(&option.value) {
                    lock(&hub.changed).push(Changed { device_id: id.into(), option: option.id.clone(), value: option.value.clone() });
                }
            }
        }
        *shown = now;
        if cancelled {
            self.report(hub, id, job);
        }
    }
}

/// One option that the user has changed at the device itself, for example with the button for the sensitivity of a mouse.
pub(crate) struct Changed {
    pub device_id: String,
    pub option: String,
    pub value: OptionValue,
}
