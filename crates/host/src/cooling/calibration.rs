// SPDX-License-Identifier: GPL-3.0-or-later
//! A sweep can only raise the speed of one fan. The ordinary controller still runs every pass.
use super::*;
use crate::telemetry::FRESH;
use nocue_core::config::{CoolingProfile, RuleKind, channel_key};

/// Start the settling clock on confirmed readback, not when a client asks or a write is queued.
const HOLD: Duration = ms(11_000);
const DEADLINE: Duration = ms(120_000);

struct Sweep {
    fan: String,
    device: String,
    index: u8,
    session: u32,
    started: Duration,
    confirmed: Option<Duration>,
    duty: u8,
}

struct Ready {
    at: Duration,
    tested: bool,
    fans: BTreeMap<String, u8>,
}

#[derive(Default)]
pub(crate) struct Calibration {
    ready: BTreeMap<String, Ready>,
    sweep: Option<Sweep>,
}

impl Calibration {
    pub fn cancel(&mut self) {
        self.sweep = None;
    }

    pub(super) fn forget(&mut self, device: &str) {
        self.ready.remove(device);
        if self.sweep.as_ref().is_some_and(|s| s.device == device) {
            self.cancel();
        }
    }

    fn expire(&mut self, now: Duration, session: u32) {
        if let Some(s) = &self.sweep
            && (s.session != session
                || !now.checked_sub(s.started).is_some_and(|age| age < DEADLINE)
                || self.ready.get(&s.device).is_none_or(|r| !now.checked_sub(r.at).is_some_and(|age| age < FRESH)))
        {
            self.cancel();
        }
    }

    pub fn current(&mut self, now: Duration, session: u32) -> Option<String> {
        self.expire(now, session);
        self.sweep.as_ref().map(|s| s.fan.clone())
    }
}

impl Hub {
    pub fn calibrate(&self, session: Option<u32>, fan: Option<String>) -> Result<(), String> {
        let session =
            session.filter(|&s| s != 0 && s != u32::MAX && s == (self.session)()).ok_or("Use noCUE on the PC connected to the fan.")?;
        let Some(fan) = fan else {
            lock(&self.calibration).cancel();
            return Ok(());
        };
        let unavailable = "Choose a running fan with duty and RPM readings under a percentage or curve. Check cooling and alerts first.";
        let (device, _) = fan.split_once('/').ok_or(unavailable)?;
        let settings = lock(&self.settings).clone();
        if !settings.usable || !self.allows_calibration() {
            return Err(unavailable.into());
        }
        let mut calibration = lock(&self.calibration);
        let now = self.clock.now();
        calibration.expire(now, session);
        if calibration.sweep.is_some() {
            return Err("A fan is already being measured. Stop calibration before starting another one.".into());
        }
        let ready = calibration.ready.get(device).filter(|r| now.checked_sub(r.at).is_some_and(|age| age < FRESH)).ok_or(unavailable)?;
        let consent = settings.config.devices.get(device).and_then(|d| d.control).unwrap_or(ready.tested);
        if !consent {
            return Err(unavailable.into());
        }
        let index = *ready.fans.get(&fan).ok_or(unavailable)?;
        calibration.sweep = Some(Sweep { device: device.into(), fan, index, session, started: now, confirmed: None, duty: 100 });
        Ok(())
    }
}

impl Cooling {
    pub(super) fn forget_calibration(&mut self) {
        lock(&self.hub.calibration).forget(&self.id);
        if self.stalled.take().is_some() {
            self.alert("calibration", None);
        }
    }

    pub(super) fn calibration_floor(
        &mut self,
        dev: &dyn CoolingDevice,
        reading: Option<&CoolingReading>,
        sample: &Sample,
        profile: Option<&CoolingProfile>,
        critical: f64,
    ) -> Option<(u8, u8)> {
        if dev.self_driving().is_some() {
            self.forget_calibration();
            return None;
        }
        let actual = |i| reading.and_then(|r| r.channels.iter().find(|c| c.index == i));
        let turning = |i| actual(i).and_then(|c| c.rpm).is_some_and(|rpm| (1..=20_000).contains(&rpm));
        if let Some(index) = self.stalled {
            if !turning(index) {
                return Some((index, 100));
            }
            self.stalled = None;
            self.alert("calibration", None);
        }

        // Leave the last five degrees to normal cooling. An air-only PC needs both chip temperatures.
        let cool = |t: f64| t > 0. && t < critical - DROP;
        let cpu = sample.sensors.get(ids::CPU_TEMPERATURE);
        let gpu = sample.sensors.get(ids::GPU_TEMPERATURE);
        let coolant = sample.sensors.get(ids::COOLANT);
        let safe = nocue_core::config::CRITICAL_COOLANT.contains(&critical)
            && coolant.map_or(!self.has_coolant && cpu.is_some() && gpu.is_some(), cool)
            && sample.hottest_elsewhere().is_none_or(cool)
            && [cpu, gpu].into_iter().flatten().all(|t| t > 0. && t < 90.)
            && self.pumps.iter().all(|(&i, p)| actual(i).and_then(|c| c.rpm).is_some_and(|rpm| p.turns(rpm)))
            && self.hub.allows_calibration();
        let mut fans = BTreeMap::new();
        if let Some(profile) = profile.filter(|_| safe) {
            for ch in &self.channels {
                // A closed RPM loop would react to the higher measured speed by lowering its own request.
                if ch.kind == ChannelKind::Fan
                    && ch.tells_duty
                    && self.channels.iter().filter(|other| ch.key == other.key).count() == 1
                    && !dev.is_unidentified_port(ch.index)
                    && profile.rule(&self.id, ch).kind != RuleKind::Rpm
                    && turning(ch.index)
                    && actual(ch.index).and_then(|c| c.duty).is_some_and(|d| (1..=100).contains(&d) && self.held.get(&ch.index) == Some(&d))
                {
                    fans.insert(channel_key(&self.id, &ch.key), ch.index);
                }
            }
        }
        let now = self.hub.clock.now();
        let mut calibration = lock(&self.hub.calibration);
        calibration.expire(now, (self.hub.session)());
        let sweep = calibration.sweep.as_ref().filter(|s| s.device == self.id);
        if let Some(index) = sweep.map(|s| s.index).filter(|&index| actual(index).is_some_and(|c| c.rpm == Some(0))) {
            calibration.forget(&self.id);
            drop(calibration);
            self.stalled = Some(index);
            self.alert(
                "calibration",
                Some(Alert::new(
                    "fan-stalled",
                    AlertLevel::Warning,
                    "Calibration stopped. Check the fan. It has been asked to run at full speed.",
                )),
            );
            return Some((index, 100));
        }
        if sweep.is_some_and(|s| fans.get(&s.fan) != Some(&s.index)) {
            calibration.cancel();
        }
        if fans.is_empty() {
            calibration.ready.remove(&self.id);
            return None;
        }
        calibration.ready.insert(self.id.clone(), Ready { at: sample.sensors.at, tested: self.is_tested, fans });
        let sweep = calibration.sweep.as_mut().filter(|s| s.device == self.id)?;
        let duty = actual(sweep.index)?.duty?;
        if duty < sweep.duty {
            sweep.confirmed = None;
        } else if now.saturating_sub(*sweep.confirmed.get_or_insert(now)) >= HOLD {
            if sweep.duty == 20 {
                calibration.cancel();
                return None;
            }
            sweep.duty -= 10;
            sweep.confirmed = None;
        }
        Some((sweep.index, sweep.duty))
    }
}
