// SPDX-License-Identifier: GPL-3.0-or-later
//! Which coolers noCUE may control. The settings say so. What they said last is also kept in a place of its own, because whoever frees the coolers
//! after a crash has to know which ones noCUE may have had, and the settings may be just what is damaged.
use crate::{SECOND, lock, within};
use nocue_core::{
    config::NoCueConfig,
    device::CoolerRescue,
    store::{CoolerMemory, Log, Settings},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

/// By the ids of the coolers. One that is not in here has an owner whom nobody has asked yet.
pub type Answers = BTreeMap<String, bool>;

/// That place. Both are quick and need neither the settings nor the data folder.
#[derive(Clone, Copy)]
pub struct Memory {
    /// Empty if nothing was ever written. An error if nobody can say.
    pub read: fn() -> Result<CoolerMemory, String>,
    /// All of it at once, or nothing.
    pub write: fn(&CoolerMemory) -> Result<(), String>,
}

struct State {
    /// None until the registry or the settings have answered.
    record: Option<CoolerMemory>,
    /// What a separate rescue process can read, even if the last write failed.
    kept: Option<CoolerMemory>,
    /// The loops that can take a cooler in this process, and whether its model is tested.
    found: BTreeMap<String, bool>,
    /// A loop may still exist for a device the owner has removed. Require a fresh discovery before it can reconnect.
    retired: BTreeSet<String>,
    learned: bool,
}

pub(crate) struct Consent {
    memory: Memory,
    state: Mutex<State>,
    /// Only discovery and settings writers wait for the registry. A cooling loop never does.
    writing: Mutex<()>,
}

impl Consent {
    pub fn recall(memory: Memory) -> Self {
        let answers = within(SECOND, "allowed coolers", memory.read).and_then(Result::ok);
        let state = State { record: answers.clone(), kept: answers, found: BTreeMap::new(), retired: BTreeSet::new(), learned: false };
        Self { memory, state: Mutex::new(state), writing: Mutex::new(()) }
    }

    pub fn known(&self) -> Option<Answers> {
        lock(&self.state).record.as_ref().map(|r| r.allowed.clone())
    }

    /// Both files gone looks like a first start. Once we have seen a good file, an empty list can be deliberate.
    pub fn recovery_answers(&self, settings: &Settings) -> Option<Answers> {
        let state = lock(&self.state);
        let known = state.record.as_ref().map(|r| &r.allowed);
        let missing = !state.learned && settings.config.devices.is_empty() && known.is_some_and(|m| !m.is_empty());
        (!settings.usable || settings.problem.is_some() || missing).then(|| known.cloned().unwrap_or_default())
    }

    /// A backup is never allowed to introduce a grant. It may still contain unrelated device settings.
    pub fn restore_answers(config: &mut NoCueConfig, answers: &Answers) {
        for (id, device) in &mut config.devices {
            if device.control == Some(true) && !answers.contains_key(id) {
                device.control = None;
            }
        }
        for (id, &may) in answers {
            config.devices.entry(id.clone()).or_default().control = Some(may);
        }
    }

    /// Prepare an edit without holding the store lock. A concurrent edit that already recovered the file wins.
    pub fn before_save(&self, before: Settings) -> impl Fn(&mut NoCueConfig) + use<> {
        let answers = self.recovery_answers(&before);
        move |config| {
            if let Some(answers) = &answers
                && *config == *before.config
            {
                Self::restore_answers(config, answers);
            }
        }
    }

    pub fn prepare(&self, rescue: &dyn CoolerRescue) {
        let state = lock(&self.state);
        rescue.permit(state.record.as_ref().map(|r| &r.allowed));
        if let Some(record) = &state.record {
            rescue.recover(&record.pending);
        }
    }

    /// Called before the loop starts. Even a tested model with no explicit answer can be left in software mode.
    pub fn discover(&self, id: &str, tested: bool, log: &dyn Log) {
        {
            let mut state = lock(&self.state);
            state.retired.remove(id);
            state.found.insert(id.to_owned(), tested);
        }
        self.save(log);
    }

    pub fn retired(&self, id: &str) -> bool {
        lock(&self.state).retired.contains(id)
    }

    pub fn outstanding(&self) -> Vec<String> {
        lock(&self.state).record.iter().flat_map(|r| r.pending.iter().cloned()).collect()
    }

    pub fn pending(&self, id: &str) -> bool {
        lock(&self.state).record.as_ref().is_some_and(|r| r.pending.contains(id))
    }

    /// Only checked after the current settings have granted control. A fresh rescue
    /// process must also be able to hand this cooler back if the service crashes.
    pub fn recoverable(&self, id: &str, tested: bool) -> bool {
        let state = lock(&self.state);
        if state.retired.contains(id) {
            return false;
        }
        let Some(kept) = &state.kept else { return tested };
        kept.pending.contains(id) || kept.allowed.get(id).copied().unwrap_or(tested)
    }

    /// A loop has finished a handback after a revocation. The settings worker flushes this on its next pass.
    pub fn returned(&self, id: &str) {
        let mut state = lock(&self.state);
        let tested = state.found.get(id).copied().unwrap_or_default();
        if let Some(record) = &mut state.record
            && !record.allowed.get(id).copied().unwrap_or(tested)
        {
            record.pending.remove(id);
        }
    }

    /// Called only after the owner and a fresh scan agree this device has left the PC.
    pub fn forget_absent(&self, id: &str, log: &dyn Log) -> bool {
        self.retire(&[id.to_owned()], log)
    }

    /// Keep unresolved handbacks across restarts. Never change an owner's consent here.
    pub fn retire(&self, ids: &[String], log: &dyn Log) -> bool {
        if ids.is_empty() {
            return true;
        }
        let _writing = lock(&self.writing);
        let Some(mut next) = lock(&self.state).record.clone() else { return false };
        for id in ids {
            next.pending.remove(id);
        }
        if let Err(e) = (self.memory.write)(&next) {
            log.problem(&format!("Could not save the confirmed cooler handbacks. {e}"));
            return false;
        }
        let mut state = lock(&self.state);
        state.kept = Some(next);
        for id in ids {
            if let Some(record) = &mut state.record {
                record.pending.remove(id);
            }
            state.found.remove(id);
            state.retired.insert(id.clone());
        }
        true
    }

    /// Only after all loops have stopped and every handback has succeeded. Otherwise leave the evidence for the next process.
    pub fn finish(&self, log: &dyn Log) {
        {
            let mut state = lock(&self.state);
            state.found.clear();
            if let Some(record) = &mut state.record {
                record.pending.clear();
            }
        }
        self.save(log);
    }

    /// Before anybody takes a cooler because of these settings.
    pub fn learn(&self, config: &NoCueConfig, log: &dyn Log) {
        let answers: Answers = config.devices.iter().filter_map(|(id, device)| Some((id.clone(), device.control?))).collect();
        {
            let mut state = lock(&self.state);
            state.record.get_or_insert_default().allowed = answers;
            state.learned = true;
        }
        self.save(log);
    }

    pub fn save(&self, log: &dyn Log) {
        let _writing = lock(&self.writing);
        let next = {
            let mut state = lock(&self.state);
            let State { record: Some(record), kept, found, .. } = &mut *state else { return };
            for (id, tested) in found {
                if record.allowed.get(id).copied().unwrap_or(*tested) {
                    record.pending.insert(id.clone());
                }
            }
            if kept.as_ref() == Some(record) {
                return;
            }
            record.clone()
        };
        match (self.memory.write)(&next) {
            Ok(()) => lock(&self.state).kept = Some(next),
            Err(e) => log.problem(&format!("Windows does not keep which coolers noCUE may control, so a crash could leave one alone. {e}")),
        }
    }
}

#[cfg(test)]
impl Default for Consent {
    fn default() -> Self {
        Self::recall(Memory { read: || Ok(CoolerMemory::default()), write: |_| Ok(()) })
    }
}
