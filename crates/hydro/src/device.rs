// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, TryLockError,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use crate::{
    cooling::{self, Program},
    models::Product,
    protocol::{Packet, Wire},
};
use nocue_core::{
    cooling::OwnRule,
    device::{
        Abilities, CoolingChannel, CoolingDevice, CoolingReading, Device, DeviceError, DeviceIdentity, DeviceMode, DeviceResult, Duties,
        LedZone, LightingDevice, SelfDriving,
    },
    limit::Limit,
};
use nocue_custody::{Seat, Situation};

pub(super) struct Cooler {
    identity: DeviceIdentity,
    channels: Vec<CoolingChannel>,
    fans: u8,
    seat: Seat,
    pub wire: Wire,
    pub zones: Vec<LedZone>,
    pub state: Mutex<State>,
    pub waiting: AtomicUsize,
    pub frame: Mutex<()>,
}

pub(super) struct State {
    // None after a reset, a failed installation or an orderly stop.
    pub program: Option<Program>,
    reports_program: bool,
    counter: u16,
    pub generation: u64,
    pub lights_touched: bool,
    pub lights_ready: bool,
}

impl State {
    fn forget(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.program = None;
        self.lights_ready = false;
    }

    fn require_control(&self) -> DeviceResult<()> {
        if self.program.is_none() {
            return Err(DeviceError::not_allowed("Take control of the Hydro cooler first."));
        }
        Ok(())
    }
}

impl Cooler {
    pub fn take(wire: Wire, model: &Product, seat: Seat, situation: &Situation<'_>, limit: &Limit) -> DeviceResult<Arc<dyn CoolingDevice>> {
        let status = cooling::status(&wire.cooling(limit)?, limit)?;
        let firmware = cooling::firmware(&status)?;
        let full = Program::full(model.fans)?;
        let turn = wire.cooling(limit)?;
        seat.take();
        full.apply(&turn, limit)?;
        drop(turn);
        wire.check(limit)?;
        let state = State {
            program: Some(full),
            reports_program: false,
            counter: cooling::counter(&status),
            generation: 0,
            lights_touched: false,
            lights_ready: false,
        };
        let identity =
            DeviceIdentity { id: situation.id.into(), name: model.name.into(), firmware: Some(firmware), is_tested: situation.is_tested };
        let cooler = Self {
            identity,
            channels: model.channels(),
            fans: model.fans,
            seat,
            wire,
            zones: model.zones(),
            state: Mutex::new(state),
            waiting: AtomicUsize::new(0),
            frame: Mutex::new(()),
        };
        cooler.calibrate(limit)?;
        Ok(Arc::new(cooler))
    }

    // Only two H115i captures support our interpretation of the settings bytes.
    // Check it against the full-speed program just acknowledged. Give a lagging
    // controller a second chance, without holding the shared Windows mutex.
    // If neither report matches, rely on the running count alone for this
    // entire connection, including after a new program or a wake from sleep.
    fn calibrate(&self, limit: &Limit) -> DeviceResult<()> {
        let mut state = self.cooling(limit)?;
        for attempt in 0..2 {
            if attempt != 0 {
                self.wire.check(limit)?;
                thread::sleep(Duration::from_millis(20).min(limit.remaining()));
            }
            let reply = self.status(&mut state, limit)?;
            let program = state.program.as_ref().ok_or_else(|| DeviceError::lost("The Hydro cooler restarted during setup."))?;
            if program.matches(&reply, self.fans) {
                state.reports_program = true;
                break;
            }
        }
        Ok(())
    }

    // A lighting frame yields between packets to anybody waiting for cooling.
    // In particular the two H150i writes can never have a colour packet between them.
    pub fn cooling(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, State>> {
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Release);
            }
        }
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let _waiting = Waiting(&self.waiting);
        loop {
            self.wire.check(limit)?;
            match self.state.try_lock() {
                Ok(state) => return Ok(state),
                Err(TryLockError::Poisoned(_)) => {
                    self.wire.close();
                    return Err(DeviceError::lost("Reconnect the Hydro cooler after an interrupted operation."));
                }
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1).min(limit.remaining())),
            }
        }
    }

    fn status(&self, state: &mut State, limit: &Limit) -> DeviceResult<Packet> {
        let reply = cooling::status(&self.wire.cooling(limit)?, limit)?;
        let firmware = cooling::firmware(&reply).inspect_err(|_| self.wire.close())?;
        if Some(&firmware) != self.identity.firmware.as_ref() {
            self.wire.close();
            return Err(DeviceError::lost("Hydro firmware changed. Reconnect the cooler."));
        }
        let count = cooling::counter(&reply);
        // Lighting advances the same 16-bit counter between status requests. Only
        // tolerate a decrease across the wrap boundary, never a changed program.
        let wrapped = state.counter >= u16::MAX - 1024 && count < 1024;
        if (count < state.counter && !wrapped)
            || (state.reports_program && state.program.as_ref().is_some_and(|p| !p.matches(&reply, self.fans)))
        {
            state.forget();
        }
        state.counter = count;
        Ok(reply)
    }

    fn install(&self, program: Program, limit: &Limit) -> DeviceResult<()> {
        let mut state = self.cooling(limit)?;
        state.require_control()?;
        let turn = self.wire.cooling(limit)?;
        if let Err(error) = program.apply(&turn, limit) {
            // An expired deadline before either write leaves the old rules in force.
            if turn.attempted() {
                state.forget();
            }
            return Err(error);
        }
        state.program = Some(program);
        Ok(())
    }
}

impl Drop for Cooler {
    fn drop(&mut self) {
        self.close()
    }
}

impl Device for Cooler {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }
    fn close(&self) {
        self.seat.leave();
        self.wire.close();
    }
}

impl CoolingDevice for Cooler {
    fn channels(&self) -> &[CoolingChannel] {
        &self.channels
    }
    fn has_coolant(&self) -> bool {
        true
    }
    fn self_driving(&self) -> Option<&dyn SelfDriving> {
        Some(self)
    }
    fn lights(self: Arc<Self>) -> Option<Arc<dyn LightingDevice>> {
        Some(self)
    }

    fn mode(&self, limit: &Limit) -> DeviceResult<DeviceMode> {
        let mut state = self.cooling(limit)?;
        if state.program.is_some() {
            self.status(&mut state, limit)?;
        }
        Ok(if state.program.is_some() { DeviceMode::Software } else { DeviceMode::Onboard })
    }

    fn set_mode(&self, mode: DeviceMode, limit: &Limit) -> DeviceResult<()> {
        let mut state = self.cooling(limit)?;
        match mode {
            DeviceMode::Software => {
                if state.program.is_none() {
                    self.status(&mut state, limit)?;
                    let full = Program::full(self.fans)?;
                    let turn = self.wire.cooling(limit)?;
                    self.seat.take();
                    full.apply(&turn, limit)?;
                    state.program = Some(full);
                }
            }
            DeviceMode::Onboard => {
                // Nothing about cooling changes on exit. The controller runs the
                // last safe program, even if lighting release fails or is stopped.
                state.forget();
                self.seat.leave();
                self.seat.confirm(self.seat.stamp());
                self.end_lights(&mut state, limit)?;
            }
        }
        Ok(())
    }

    fn read(&self, limit: &Limit) -> DeviceResult<CoolingReading> {
        let mut state = self.cooling(limit)?;
        state.require_control()?;
        let reply = self.status(&mut state, limit)?;
        Ok(cooling::reading(&reply, self.fans, state.reports_program))
    }

    fn set_duties(&self, duties: &Duties, limit: &Limit) -> DeviceResult<Duties> {
        self.wire.check(limit)?;
        let (program, held) = Program::duties(self.fans, duties)?;
        self.install(program, limit)?;
        Ok(held)
    }
}

impl SelfDriving for Cooler {
    fn abilities(&self) -> Abilities {
        Abilities { most_points: cooling::POINTS, steps: [(0, cooling::STEPS.to_vec())].into() }
    }
    fn set_rules(&self, rules: &BTreeMap<u8, OwnRule>, limit: &Limit) -> DeviceResult<()> {
        self.wire.check(limit)?;
        self.install(Program::rules(self.fans, rules)?, limit)
    }
}
