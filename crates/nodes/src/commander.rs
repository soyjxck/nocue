// SPDX-License-Identifier: GPL-3.0-or-later
// A Commander PRO holds its last fixed duties indefinitely. The emergency fallback is
// 100% on all six ports. See cooling::rescue and the safety notes in lib.rs.
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use nocue_core::{
    device::{
        CoolingChannel, CoolingDevice, CoolingReading, DeviceError, DeviceIdentity, DeviceMode, DeviceResult, Duties, LightingDevice,
    },
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
};
use nocue_custody::{Coolers, Model, Safety, Seat, Situation, Voice};
use nocue_hid::{CORSAIR_MUTEX, SharedMutex};

use crate::{
    cooling,
    layout::Layout,
    lights::Node,
    models::{product, products},
    protocol::{Wire, usable},
    settings::Control,
};

pub struct CommanderPro {
    mutex: Arc<SharedMutex>,
    // Six fans take six separate requests. After a rescue, an old stalled writer must
    // not resume halfway through that list. Nothing holds this lock during I/O.
    writers: Mutex<HashMap<String, Weak<AtomicBool>>>,
}

pub type CommanderPros = Coolers<CommanderPro>;

pub fn commander_pros(hid: Arc<dyn HidSystem>) -> CommanderPros {
    with_mutex(hid, CORSAIR_MUTEX)
}

pub(super) fn with_mutex(hid: Arc<dyn HidSystem>, name: &str) -> CommanderPros {
    Coolers::new(CommanderPro { mutex: Arc::new(SharedMutex::new(name)), writers: Mutex::default() }, hid)
}

impl CommanderPro {
    fn writer(&self, path: &str, new: Option<&Arc<AtomicBool>>, is_taken: &dyn Fn() -> bool) -> DeviceResult<()> {
        let mut writers = self.writers.lock().unwrap_or_else(PoisonError::into_inner);
        // Especially if the rescue had to proceed without the Windows mutex, don't revoke
        // a new writer that just took its seat while we were waiting.
        if is_taken() {
            return Err(DeviceError::stopped());
        }
        if let Some(old) = writers.remove(path).and_then(|flag| flag.upgrade()) {
            old.store(true, Ordering::Release);
        }
        if let Some(flag) = new {
            writers.retain(|_, value| value.strong_count() != 0);
            writers.insert(path.into(), Arc::downgrade(flag));
        }
        Ok(())
    }
}

impl Model for CommanderPro {
    fn name(&self) -> &str {
        "Commander PRO"
    }
    fn prefix(&self) -> &str {
        "commander-pro"
    }
    fn products(&self) -> Vec<u16> {
        products(true)
    }
    fn safety(&self) -> Safety {
        Safety::Told
    }
    fn is_tested(&self, _: &HidInfo) -> bool {
        false
    }

    fn is_cooler(&self, info: &HidInfo) -> bool {
        product(info).is_some_and(|p| p.fans)
    }

    fn describe(&self, info: &HidInfo) -> String {
        product(info).map_or(self.name(), |p| p.name).into()
    }

    fn take(&self, voice: Voice, seat: Seat, situation: &Situation<'_>, limit: &Limit) -> DeviceResult<Arc<dyn CoolingDevice>> {
        let model = product(situation.info).filter(|p| p.fans).ok_or_else(|| DeviceError::not_allowed("Unknown fan controller."))?;
        let wire = Wire::new(Box::new(voice), self.mutex.clone())?;
        let turn = wire.cooling(limit, false)?;
        let firmware = cooling::firmware(&turn, limit)?;
        let ports = cooling::connected(&turn, limit)?;
        seat.take();
        self.writer(&situation.info.path, Some(&wire.withdrawn), &|| false)?;
        let channels = cooling::start(&turn, ports, limit)?;
        drop(turn);
        wire.check(limit)?;
        let identity = DeviceIdentity {
            id: situation.id.to_owned(),
            name: model.name.into(),
            firmware: Some(firmware),
            is_tested: situation.is_tested,
        };
        let layout = Layout::new(model, situation.options);
        let control = Control::new(seat, ports, channels, situation.options);
        Ok(Arc::new(Node::new(wire, identity, layout, Some(control))))
    }

    fn release(&self, voice: &Voice, limit: &Limit, _: bool, is_taken: &dyn Fn() -> bool) -> DeviceResult<bool> {
        let wire = Wire::new(Box::new(voice.clone()), self.mutex.clone())?;
        let turn = wire.cooling(limit, true)?;
        self.writer(&voice.info().path, None, is_taken)?;
        cooling::rescue(&turn, limit)
    }

    fn is_sign_of_control(&self, info: &HidInfo, report: &[u8]) -> bool {
        // No echo. Even a zero ACK can be a fan write. Custody counts three answers and
        // excludes those that could have been ours before recognising another controller.
        usable(info) && report.len() == info.input_len && report.starts_with(&[0, 0])
    }
}

impl CoolingDevice for Node {
    fn channels(&self) -> &[CoolingChannel] {
        self.control.as_ref().map_or(&[], |c| c.channels.as_slice())
    }
    fn is_unidentified_port(&self, index: u8) -> bool {
        self.control.as_ref().is_some_and(|c| c.unidentified(index))
    }
    fn has_coolant(&self) -> bool {
        false
    }

    fn mode(&self, limit: &Limit) -> DeviceResult<DeviceMode> {
        let state = self.cooling(limit)?;
        let turn = self.wire.cooling(limit, false)?;
        cooling::check_map(&turn, self.control()?.ports, limit)?;
        // The hardware cannot name its owner. Software means this handle took control.
        // After an orderly handback, re-check every duty the controller can report.
        let mode = state.mode.ok_or_else(|| DeviceError::bad_reply("The fan settings are unconfirmed."))?;
        if mode == DeviceMode::Onboard {
            cooling::confirms(&turn, self.channels(), &state.handed_back, limit)?;
        }
        Ok(mode)
    }

    fn set_mode(&self, mode: DeviceMode, limit: &Limit) -> DeviceResult<()> {
        let mut state = self.cooling(limit)?;
        let control = self.control()?;
        let seat = &control.seat;
        state.switch(None);
        match mode {
            DeviceMode::Software => {
                let turn = self.wire.cooling(limit, false)?;
                cooling::check_map(&turn, control.ports, limit)?;
                seat.take();
                cooling::ensure_full(&turn, self.channels(), limit)?;
            }
            DeviceMode::Onboard => {
                seat.leave();
                let stamp = seat.stamp();
                let duties = control.goodbye();
                let result = self.wire.cooling(limit, false).and_then(|turn| {
                    cooling::set(&turn, &duties, limit)?;
                    // A port that was empty at setup may now have a fan on it. Never confirm
                    // a partial list as safe. Custody can still rescue all six independently.
                    cooling::check_map(&turn, control.ports, limit)?;
                    cooling::confirms(&turn, self.channels(), &duties, limit)
                });
                if result.is_ok() {
                    state.handed_back = duties;
                    seat.confirm(stamp);
                }
                // The built-in light timeout is independent of the fan safety result.
                let _ = self.release_ports(&mut state, limit);
                result?;
            }
        }
        state.switch(Some(mode));
        Ok(())
    }

    fn read(&self, limit: &Limit) -> DeviceResult<CoolingReading> {
        // A sample owns the mode, but only one question at a time owns the wire.
        let state = self.sampling(limit)?;
        if state.mode != Some(DeviceMode::Software) {
            return Err(DeviceError::not_allowed("Take control of the fans before reading them."));
        }
        cooling::sample(&self.wire, self.control()?, limit)
    }

    fn set_duties(&self, duties: &Duties, limit: &Limit) -> DeviceResult<Duties> {
        self.wire.check(limit)?;
        let duties = self.control()?.duties(duties)?;
        let state = self.cooling(limit)?;
        if state.mode != Some(DeviceMode::Software) {
            return Err(DeviceError::not_allowed("Take control of the fans before setting their speeds."));
        }
        cooling::set(&self.wire.cooling(limit, false)?, &duties, limit)?;
        Ok(duties)
    }

    fn lights(self: Arc<Self>) -> Option<Arc<dyn LightingDevice>> {
        Some(self)
    }
}
