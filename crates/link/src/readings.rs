// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/lsh/lsh.go getDeviceData, getTemperatureProbe (GPL-3.0-or-later).
// The first record is reserved. Logical channel 1 is the second record.
use crate::{catalog::Role, chain::Chain};
use nocue_bragi::{Call, File};
use nocue_core::{
    device::{ChannelReading, CoolingReading, DeviceError, DeviceResult, Fault, Measured},
    sensor::SensorKind,
};

type Records<'a> = &'a [[u8; 3]];
fn records(data: &[u8], max: u8, speeds: bool) -> DeviceResult<Records<'_>> {
    let invalid = || DeviceError::bad_reply("The LINK hub returned an incomplete set of readings.");
    let (&n, bytes) = data.split_first().ok_or_else(invalid)?;
    // getDeviceData accepts 01 on the speed file and 00/01 for temperatures.
    let valid = bytes.first() == Some(&1) || (!speeds && bytes.first() == Some(&0));
    if n <= max || n > 26 || !valid {
        return Err(invalid());
    }
    bytes.as_chunks::<3>().0.get(..usize::from(n)).ok_or_else(invalid)
}
fn temperature(records: Records<'_>, index: u8, coolant: bool) -> Option<i16> {
    let &[status, lo, hi] = records.get(usize::from(index))?;
    let value = i16::from_le_bytes([lo, hi]);
    let range = if coolant { 10..=990 } else { -400..=1250 };
    (status == 0 && range.contains(&value)).then_some(value)
}
fn rpm(records: Records<'_>, index: u8) -> Option<u16> {
    let &[status, lo, hi] = records.get(usize::from(index))?;
    let rpm = u16::from_le_bytes([lo, hi]);
    (status == 0 && rpm <= 10_000).then_some(rpm)
}
fn fatal(e: &DeviceError) -> bool {
    e.is_lost() || e.fault == Fault::Stopped
}

impl Chain {
    fn hottest(&self, data: &[u8]) -> Option<i16> {
        let records = records(data, self.max_index(), false).ok()?;
        self.items.iter().filter(|item| item.model.coolant()).filter_map(|item| temperature(records, item.index, true)).max()
    }

    pub fn sample(&self, call: &mut Call<'_>, stale: bool, first_probe: &mut Option<u8>) -> DeviceResult<CoolingReading> {
        // A capture after a pause repeated the last measurement once. Never return that old sample.
        let temperatures = |call: &mut Call<'_>| call.temperatures(|data| self.hottest(data));
        let speeds = |call: &mut Call<'_>| call.measure(File::LINK_SPEEDS);
        if stale {
            temperatures(call)?;
            speeds(call)?;
        }
        let t = temperatures(call);
        let t = t.as_deref().map_err(Clone::clone).and_then(|v| records(v, self.max_index(), false));
        if let Err(e) = &t
            && fatal(e)
        {
            return Err(e.clone());
        }
        let s = speeds(call);
        let s = s.as_deref().map_err(Clone::clone).and_then(|v| records(v, self.max_index(), true));
        if let (Err(t), Err(s)) = (&t, &s) {
            return Err(if fatal(s) { s } else { t }.clone());
        }
        let mut reading = CoolingReading { broken: s.as_ref().err().filter(|e| fatal(e)).cloned(), ..Default::default() };
        for c in &self.channels {
            reading.channels.push(ChannelReading { index: c.index, rpm: s.as_ref().ok().and_then(|r| rpm(r, c.index)), duty: None });
        }
        // A PSU's fan may stop normally. Keep its tachometer out of both the motor
        // list and the controller's stalled-fan checks, even at zero RPM.
        if let Ok(records) = s {
            for i in self.items.iter().filter(|item| item.model.role == Role::Supply) {
                if let Some(value) = rpm(records, i.index).filter(|&v| v != 1) {
                    reading.others.push(Measured {
                        id: format!("{}-fan-rpm", i.key),
                        name: format!("{} fan speed", i.name),
                        kind: SensorKind::Speed,
                        value: f64::from(value),
                    });
                }
            }
        }
        if let Ok(records) = t {
            let mut missing = false;
            let mut hottest = None;
            let mut multiple = 0;
            for i in &self.items {
                let coolant = i.model.coolant();
                if !coolant && !matches!(i.model.role, Role::Probe | Role::ThermometerFan | Role::Duo | Role::Supply) {
                    continue;
                }
                if coolant {
                    multiple += 1;
                }
                let Some(temp) = temperature(records, i.index, coolant) else {
                    missing |= coolant;
                    continue;
                };
                if i.model.role == Role::Supply && temp <= 10 {
                    continue;
                }
                let value = f64::from(temp) / 10.0;
                if coolant {
                    hottest = Some(hottest.map_or(value, |v: f64| v.max(value)));
                } else if matches!(i.model.role, Role::Duo | Role::Probe) && *first_probe.get_or_insert(i.index) == i.index {
                    // The chain is verified before each sample. Never transfer an alias to another slot.
                    reading.probe = Some(value);
                }
                let suffix = if coolant { "coolant" } else { "temperature" };
                reading.others.push(Measured {
                    id: format!("{}-{suffix}", i.key),
                    name: format!("{} {suffix}", i.name),
                    kind: SensorKind::Temperature,
                    value,
                });
            }
            // Do not let a healthy loop hide a failed sensor on another. Keep every valid individual measurement.
            if !missing {
                reading.coolant = hottest;
            }
            if multiple == 1 {
                reading.others.retain(|v| !v.id.ends_with("-coolant"));
            }
        }
        Ok(reading)
    }
}
