// SPDX-License-Identifier: GPL-3.0-or-later
//! The same handback policy as custody's Safety::Lasting, over WinUSB.
//! There is no software mode on the wire. Taking control means installing
//! a complete safe program. Handback just stops changing it, even on a crash.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use nocue_core::{
    cooling::OwnRule,
    device::{
        Abilities, ChannelKind, CoolerRescue, CoolingChannel, CoolingDevice, CoolingReading, Device, DeviceError, DeviceIdentity,
        DeviceMode, DeviceResult, Duties, Family, Found, Handback, LightingDevice, SelfDriving, Which,
    },
    limit::Limit,
    option::Options,
    usb::UsbSystem,
};

use super::{AsetekFamily, COOLING_PREFIX, Connection, Protocol::Pro, profile::Profile, unexpected};

pub struct AsetekCoolers {
    family: AsetekFamily,
    // Revocation invalidates even a handle still opening or mid-profile.
    // Re-enabling control creates a fresh token, never revives the old one.
    allowed: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    seen: Mutex<BTreeSet<String>>,
}

impl AsetekCoolers {
    pub fn new(usb: Arc<dyn UsbSystem>) -> Self {
        Self { family: AsetekFamily::new(usb), allowed: Mutex::default(), seen: Mutex::default() }
    }
}

impl Family<dyn CoolingDevice> for AsetekCoolers {
    fn name(&self) -> &str {
        self.family.name()
    }

    fn products(&self) -> Vec<u16> {
        self.family.products()
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        let found: Vec<_> = self.family.candidates(true)?.into_iter().map(|c| c.found).collect();
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).extend(found.iter().map(|c| c.id.clone()));
        Ok(found)
    }

    fn open(&self, id: &str, _: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn CoolingDevice>>> {
        limit.check()?;
        let Some(c) = self.family.candidates(true)?.into_iter().find(|c| c.found.id == id) else { return Ok(None) };
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).insert(id.into());
        let allowed = self.allowed.lock().unwrap_or_else(PoisonError::into_inner).get(id).cloned();
        let Some(allowed) = allowed else {
            return Err(DeviceError::not_allowed("Allow noCUE to control this Hydro cooler first."));
        };
        let wire = self.family.connect(c, Some(allowed), limit)?;
        let channels = (0..=wire.protocol.fans())
            .map(|index| {
                let (kind, name) = match index {
                    0 => (ChannelKind::Pump, "Pump".into()),
                    _ => (ChannelKind::Fan, format!("Fan {index}")),
                };
                CoolingChannel { index, key: index.to_string(), kind, name, tells_duty: false }
            })
            .collect();
        let cooler = Cooler { wire, channels, pump: Mutex::new(None) };
        cooler.set_mode(DeviceMode::Software, limit)?;
        Ok(Some(Arc::new(cooler)))
    }
}

impl CoolerRescue for AsetekCoolers {
    fn permit(&self, control: Option<&BTreeMap<String, bool>>) {
        let mut allowed = self.allowed.lock().unwrap_or_else(PoisonError::into_inner);
        allowed.retain(|id, token| {
            let keep = control.and_then(|settings| settings.get(id)) == Some(&true);
            if !keep {
                token.store(false, Ordering::Release);
            }
            keep
        });
        for (id, &yes) in control.into_iter().flatten() {
            if yes && id.starts_with(COOLING_PREFIX) {
                allowed.entry(id.clone()).or_insert_with(|| Arc::new(AtomicBool::new(true)));
            }
        }
    }

    fn recover(&self, pending: &BTreeSet<String>) {
        // Record the previous owner's IDs for handback, never for permission.
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.extend(pending.iter().filter(|id| id.starts_with(COOLING_PREFIX)).cloned());
    }

    fn is_concerned(&self) -> bool {
        false
    }

    fn distrust(&self) {}

    fn hand_back(&self, _: Which, _: &Limit) -> Handback {
        if self.seen.lock().unwrap_or_else(PoisonError::into_inner).is_empty() {
            Handback::NoCooler
        } else {
            Handback::Done { rescued: false }
        }
    }

    fn hand_back_one(&self, id: &str, _: &Limit) -> Handback {
        if self.seen.lock().unwrap_or_else(PoisonError::into_inner).contains(id) {
            Handback::Done { rescued: false }
        } else {
            Handback::NoCooler
        }
    }
}

struct Cooler {
    wire: Connection,
    channels: Vec<CoolingChannel>,
    // Also serializes entire profiles and samples, not just USB exchanges.
    // None until installation succeeds, after a detected reset or on release.
    pump: Mutex<Option<u8>>,
}

impl Cooler {
    fn turn(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, Option<u8>>> {
        loop {
            self.wire.live(limit)?;
            match self.pump.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1).min(limit.remaining())),
                Err(TryLockError::Poisoned(_)) => {
                    self.wire.close();
                    return Err(DeviceError::lost("Reconnect the Hydro cooler after an interrupted operation."));
                }
            }
        }
    }

    fn active(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, Option<u8>>> {
        let guard = self.turn(limit)?;
        self.wire.check(limit)?;
        if guard.is_none() {
            return Err(DeviceError::not_allowed("Take control of the Hydro cooler first."));
        }
        Ok(guard)
    }

    fn install(&self, profile: Profile, limit: &Limit) -> DeviceResult<()> {
        let mut pump = self.active(limit)?;
        // No sequence number can distinguish a late reply from an answer to
        // another write. Leave the safe packets in place and retire the port.
        profile.apply(&self.wire, *pump, limit).inspect_err(|_| self.wire.close())?;
        *pump = Some(profile.pump);
        Ok(())
    }

    fn take(&self, limit: &Limit) -> DeviceResult<u8> {
        // Before changing anything verify the sensor, every expected fan
        // reply, and the pump. Zero RPM is a reading the host must see.
        let reading = self.wire.sample(limit)?;
        if let Some(error) = reading.broken {
            return Err(error);
        }
        if reading.channels.iter().any(|c| c.rpm.is_none()) {
            return Err(unexpected());
        }
        if matches!(self.wire.protocol, Pro(_)) {
            self.wire.pump_mode(limit)?;
        }
        let profile = Profile::full(self.wire.protocol)?;
        profile.apply(&self.wire, None, limit)?;
        Ok(profile.pump)
    }
}

impl Device for Cooler {
    fn identity(&self) -> &DeviceIdentity {
        &self.wire.identity
    }

    fn close(&self) {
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

    fn mode(&self, limit: &Limit) -> DeviceResult<DeviceMode> {
        let mut pump = self.turn(limit)?;
        self.wire.check(limit)?;
        // The PRO's pump mode is the only setting we can ask for. A change
        // can mean a reset, so the host must install its rules again.
        if let (Pro(_), Some(expected)) = (self.wire.protocol, *pump)
            && self.wire.pump_mode(limit).inspect_err(|_| self.wire.close())? != expected
        {
            *pump = None;
        }
        Ok(if pump.is_some() { DeviceMode::Software } else { DeviceMode::Onboard })
    }

    fn set_mode(&self, mode: DeviceMode, limit: &Limit) -> DeviceResult<()> {
        let mut pump = self.turn(limit)?;
        if mode == DeviceMode::Onboard {
            *pump = None;
            return Ok(());
        }
        self.wire.check(limit)?;
        if pump.is_none() {
            *pump = Some(self.take(limit).inspect_err(|_| self.wire.close())?);
        }
        Ok(())
    }

    fn read(&self, limit: &Limit) -> DeviceResult<CoolingReading> {
        let _turn = self.active(limit)?;
        let reading = self.wire.sample(limit).inspect_err(|_| self.wire.close())?;
        if reading.broken.is_some() {
            self.wire.close();
        }
        Ok(reading)
    }

    fn set_duties(&self, duties: &Duties, limit: &Limit) -> DeviceResult<Duties> {
        self.wire.check(limit)?;
        if duties.len() != self.channels.len() || self.channels.iter().any(|ch| duties.get(&ch.index) != Some(&100)) {
            return Err(DeviceError::not_allowed("Use coolant rules or set the Hydro pump and every fan to full speed."));
        }
        self.install(Profile::full(self.wire.protocol)?, limit)?;
        Ok(duties.clone())
    }

    fn self_driving(&self) -> Option<&dyn SelfDriving> {
        Some(self)
    }

    fn lights(self: Arc<Self>) -> Option<Arc<dyn LightingDevice>> {
        None
    }
}

impl SelfDriving for Cooler {
    fn abilities(&self) -> Abilities {
        let protocol = self.wire.protocol;
        Abilities { most_points: protocol.points(), steps: [(0, protocol.steps().to_vec())].into() }
    }

    fn set_rules(&self, rules: &BTreeMap<u8, OwnRule>, limit: &Limit) -> DeviceResult<()> {
        self.wire.check(limit)?;
        self.install(Profile::new(self.wire.protocol, rules)?, limit)
    }
}
