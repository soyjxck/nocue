// SPDX-License-Identifier: GPL-3.0-or-later
// PawnIO.Modules 0.2.12, IntelMSR.p and AMDFamily17.p (LGPL-2.1-or-later), ioctl_read_msr and ioctl_read_smn.
// PawnIO.Modules 0.2.12, AMDFamily10.p (LGPL-2.1-or-later), ioctl_read_miscctl and ioctl_read_smu.
// LibreHardwareMonitorLib/Hardware/Cpu/{Amd10Cpu,Amd17Cpu,IntelCpu}.cs (LibreHardwareMonitor, MPL-2.0),
// DecodeReportedTemperature and Update, AMD Tctl fields and package energy counter units.
use std::time::{Duration, Instant};

use super::{
    Command, Module, Msr, Session,
    bus::{self, BusMutex},
    win,
};

pub(super) fn average_clock(frequencies: impl Iterator<Item = u32>) -> Option<f64> {
    let mut count = 0u32;
    let mut total = 0.0;
    for mhz in frequencies {
        if !(1..=20_000).contains(&mhz) {
            return None;
        }
        total += f64::from(mhz);
        count = count.checked_add(1)?;
    }
    (count > 0).then(|| total / f64::from(count))
}

pub(crate) struct Processor {
    session: Session,
    pci: Option<Box<dyn BusMutex>>,
    energy: Option<Energy>,
}

impl Processor {
    pub(crate) fn open() -> Option<Self> {
        let (family, model) = win::family_model();
        let module = if win::amd() {
            match family {
                0x10..=0x16 => Module::Amd10 { family, model },
                0x17..=0x1A => Module::Amd17,
                _ => return None,
            }
        } else {
            Module::IntelMsr
        };
        let session = Session::open(module, None).ok().flatten()?;
        let pci = if module != Module::IntelMsr { Some(win::pci_mutex().ok()?) } else { None };
        let mut processor = Self::new(session, pci);
        if module == Module::IntelMsr && family == 6 && matches!(model, 0x37 | 0x4A | 0x4C | 0x4D | 0x5A | 0x5D | 0x75) {
            // Silvermont and Airmont use a different RAPL scale.
            if let Some(energy) = processor.energy.as_mut() {
                energy.joules_per_tick = 1.0e-6 / energy.joules_per_tick;
            }
        }
        Some(processor)
    }

    pub(super) fn new(mut session: Session, pci: Option<Box<dyn BusMutex>>) -> Self {
        let unit = match session.module {
            Module::Amd17 => Some(Msr::AmdEnergyUnit),
            Module::IntelMsr => Some(Msr::IntelEnergyUnit),
            _ => None,
        };
        let energy = unit.and_then(|msr| session.execute(Command::Read(msr)).ok()).and_then(Energy::from_unit);
        Self { session, pci, energy }
    }

    pub(crate) fn is_amd(&self) -> bool {
        self.pci.is_some()
    }

    pub(crate) fn measures_power(&self) -> bool {
        self.energy.is_some()
    }

    pub(crate) fn temperature(&mut self) -> Option<f64> {
        if let Some(pci) = &self.pci {
            // SMN reads use a shared PCI index/data pair. Skip a contended sample.
            let _guard = bus::lock(&**pci, 0).ok()?;
            let raw = self.session.execute(Command::AmdControlTemperature).ok()?;
            let raw = u32::try_from(raw).ok()?;
            match self.session.module {
                Module::Amd10 { family, model } => legacy_temperature(family, model, raw),
                Module::Amd17 => amd_temperature(raw),
                _ => None,
            }
        } else {
            let status = self.session.execute(Command::Read(Msr::PackageStatus)).ok()?;
            let target = self.session.execute(Command::Read(Msr::TemperatureTarget)).ok()?;
            package_temperature(status, target)
        }
    }

    pub(crate) fn watts(&mut self, now: Instant) -> Option<f64> {
        let counter = if self.is_amd() { Msr::AmdEnergy } else { Msr::IntelEnergy };
        let energy = self.energy.as_mut()?;
        let value = self.session.execute(Command::Read(counter)).ok().and_then(|v| u32::try_from(v).ok());
        energy.sample(now, value)
    }
}

pub(crate) fn package_temperature(status: u64, target: u64) -> Option<f64> {
    let tj_max = (target >> 16) & 0xFF;
    let distance = (status >> 16) & 0x7F;
    if status & (1 << 31) == 0 || matches!(tj_max, 0 | 255) || distance >= tj_max {
        return None;
    }
    Some((tj_max - distance) as f64)
}

fn legacy_temperature(family: u16, model: u8, raw: u32) -> Option<f64> {
    let selector = (raw >> 16) & 3;
    if family == 0x15 && matches!(model, 0x60..=0x7F) && selector != 0 {
        return None;
    }
    let shifted = matches!(family, 0x15 | 0x16) && selector == 3;
    let mut ticks = raw >> 21;
    if shifted && family == 0x15 && model <= 0x0F {
        ticks &= 0x7FC;
    }
    let tctl = f64::from(ticks) / 8.0 - if shifted { 49.0 } else { 0.0 };
    (0.0 < tctl && tctl <= 150.0).then_some(tctl)
}

fn amd_temperature(raw: u32) -> Option<f64> {
    // Report Tctl as such. Early Zen models can have a model-specific die offset.
    let shift = raw & (1 << 19) != 0 || raw & 0x30000 == 0x30000;
    let tctl = f64::from(raw >> 21) / 8.0 - if shift { 49.0 } else { 0.0 };
    (0.0 < tctl && tctl <= 150.0).then_some(tctl)
}

struct Energy {
    joules_per_tick: f64,
    baseline: Option<(Instant, u32)>,
}

impl Energy {
    fn from_unit(raw: u64) -> Option<Self> {
        let exponent = (raw >> 8) & 31;
        // Reject an unimplemented register and bogus units before sampling.
        if !(1..=24).contains(&exponent) || raw >> 32 != 0 {
            return None;
        }
        Some(Self { joules_per_tick: 1.0 / f64::from(1u32 << exponent), baseline: None })
    }

    fn sample(&mut self, now: Instant, raw: Option<u32>) -> Option<f64> {
        let before = self.baseline.take();
        let value = raw?;
        self.baseline = Some((now, value));
        let (time, previous) = before?;
        let elapsed = now.saturating_duration_since(time);
        if !(Duration::from_millis(10)..=Duration::from_secs(5)).contains(&elapsed) {
            return None;
        }
        // These are wrapping 32-bit counters. Reject resets that look like implausible power.
        let watts = f64::from(value.wrapping_sub(previous)) * self.joules_per_tick / elapsed.as_secs_f64();
        (watts > 0.0 && watts <= 2000.0).then_some(watts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amd_control_temperature_includes_both_range_indicators() {
        assert_eq!(amd_temperature(500 << 21), Some(62.5));
        assert_eq!(amd_temperature(892 << 21 | 1 << 19), Some(62.5));
        assert_eq!(amd_temperature(892 << 21 | 3 << 16), Some(62.5));
        for invalid in [0, u32::MAX, 100 << 21 | 1 << 19] {
            assert_eq!(amd_temperature(invalid), None);
        }
    }

    #[test]
    fn energy_wrap_and_invalid_samples() {
        let now = Instant::now();
        assert!(Energy::from_unit(0).is_none() && Energy::from_unit(u64::MAX).is_none());
        let mut energy = Energy::from_unit(16 << 8).unwrap();
        assert_eq!(energy.sample(now, Some(u32::MAX - 65535)), None);
        assert_eq!(energy.sample(now + Duration::from_secs(1), Some(0)), Some(1.0));
        assert_eq!(energy.sample(now + Duration::from_secs(2), Some(u32::MAX)), None);
        assert_eq!(energy.sample(now + Duration::from_secs(3), None), None);
        assert_eq!(energy.sample(now + Duration::from_secs(4), Some(100)), None);
        assert_eq!(energy.sample(now + Duration::from_secs(10), Some(200)), None);
    }

    #[test]
    fn clock_averages_only_complete_windows_readings() {
        assert_eq!(average_clock([3200, 4000].into_iter()), Some(3600.0));
        assert_eq!(average_clock([3200, 0].into_iter()), None);
        assert_eq!(average_clock([u32::MAX].into_iter()), None);
        assert_eq!(average_clock(std::iter::empty()), None);
    }
}
