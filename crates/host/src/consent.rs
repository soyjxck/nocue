// SPDX-License-Identifier: GPL-3.0-or-later
//! Which coolers noCUE may control. The settings say so. What they said last is also kept in a place of its own, because whoever frees the coolers
//! after a crash has to know which ones noCUE may have had, and the settings may be just what is damaged.
use crate::{SECOND, lock, within};
use nocue_core::{
    config::NoCueConfig,
    device::CoolerRescue,
    store::{CoolerMemory, Log},
};
use std::{collections::BTreeMap, sync::Mutex};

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
    /// The loops that can take a cooler in this process, and whether its model is tested.
    found: BTreeMap<String, bool>,
}

pub(crate) struct Consent {
    memory: Memory,
    state: Mutex<State>,
    /// Only discovery and settings writers wait for the registry. A cooling loop never does.
    kept: Mutex<Option<CoolerMemory>>,
}

impl Consent {
    pub fn recall(memory: Memory) -> Self {
        let answers = within(SECOND, "allowed coolers", memory.read).and_then(Result::ok);
        let state = State { record: answers.clone(), found: BTreeMap::new() };
        Self { memory, state: Mutex::new(state), kept: Mutex::new(answers) }
    }

    pub fn known(&self) -> Option<Answers> {
        lock(&self.state).record.as_ref().map(|r| r.allowed.clone())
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
        lock(&self.state).found.insert(id.to_owned(), tested);
        self.save(log);
    }

    pub fn pending(&self, id: &str) -> bool {
        lock(&self.state).record.as_ref().is_some_and(|r| r.pending.contains(id))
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
        lock(&self.state).record.get_or_insert_default().allowed = answers;
        self.save(log);
    }

    fn save(&self, log: &dyn Log) {
        let mut kept = lock(&self.kept);
        let next = {
            let mut state = lock(&self.state);
            let State { record: Some(record), found } = &mut *state else { return };
            for (id, tested) in found {
                if record.allowed.get(id).copied().unwrap_or(*tested) {
                    record.pending.insert(id.clone());
                }
            }
            record.clone()
        };
        if kept.as_ref() != Some(&next) {
            match (self.memory.write)(&next) {
                Ok(()) => *kept = Some(next),
                Err(e) => {
                    log.problem(&format!("Windows does not keep which coolers noCUE may control, so a crash could leave one alone. {e}"))
                }
            }
        }
    }
}

#[cfg(test)]
impl Default for Consent {
    fn default() -> Self {
        Self::recall(Memory { read: || Ok(CoolerMemory::default()), write: |_| Ok(()) })
    }
}
