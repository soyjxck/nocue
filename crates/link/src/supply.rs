// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/lsh/lsh.go getDeviceData, transfer and web/lsh.html
// (GPL-3.0-or-later). The supply reports volts and amps only. Power is an estimate.
use crate::{
    catalog::Role,
    chain::{Chain, Item},
};
use nocue_bragi::{File, Wire, Wrapping};
use nocue_core::{
    config::CRITICAL_COOLANT,
    device::{CoolingReading, DeviceResult, Fault, Measured},
    limit::Limit,
    sensor::SensorKind,
};
use std::time::Duration;

const VOLTS: File = File::read_only(0x28, None);
const AMPS: File = File::read_only(0x29, None);

// Two bytes of file metadata, then a little-endian rail count and four bytes
// per rail. These reports have no confirmed file type. Only pair complete sets.
fn values(data: &[u8]) -> Option<[u16; 3]> {
    let [_, _, 3, 0, _, _, a, b, _, _, c, d, _, _, e, f, ..] = *data else { return None };
    Some([[a, b], [c, d], [e, f]].map(u16::from_le_bytes))
}

fn measure(wire: &Wire, limit: &Limit, psu: &Item, out: &mut Vec<Measured>) -> DeviceResult<()> {
    // 0x19 is the reserved PSU address, independent of the inventory slot.
    // Never set a mode here, even if the PSU refuses to answer.
    let target = wire.at(Wrapping::Link(0x19))?;
    let mut call = target.call(limit);
    // Require both closes to succeed. A lost connection must reach the cooling
    // loop even if it happened on the last optional packet.
    let Some(volts) = values(&call.discover(VOLTS)?) else { return Ok(()) };
    // Reject empty, implausible or out-of-order replies before asking for current.
    if !matches!(volts, [2000..=4300, 4301..=7000, 8000..=16000]) {
        return Ok(());
    }
    let Some(amps) = values(&call.discover(AMPS)?) else { return Ok(()) };
    // A duplicate voltage report can have the same echo as the current read.
    // An empty last rail is indistinguishable from a zero-padded short file.
    if amps == volts || amps[2] == 0 || amps.iter().any(|&v| v > 20_000) {
        return Ok(());
    }
    let mut watts = 0.0;
    for (i, ((mv, ca), rail)) in volts.into_iter().zip(amps).zip(["3.3 V", "5 V", "12 V"]).enumerate() {
        let voltage = f64::from(mv) / 1000.0;
        let current = f64::from(ca) / 100.0;
        watts += voltage * current;
        for (suffix, kind, value) in [("voltage", SensorKind::Voltage, voltage), ("current", SensorKind::Current, current)] {
            out.push(Measured {
                id: format!("{}-rail-{}-{suffix}", psu.key, i + 1),
                name: format!("{} {rail} {suffix}", psu.name),
                kind,
                value,
            });
        }
    }
    out.push(Measured {
        id: format!("{}-estimated-output", psu.key),
        name: format!("{} estimated output", psu.name),
        kind: SensorKind::Power,
        value: watts,
    });
    Ok(())
}

impl Chain {
    pub fn read_supply(&self, wire: &Wire, limit: &Limit, reading: &mut CoolingReading) {
        let mut supplies = self.items.iter().filter(|i| i.model.role == Role::Supply);
        let Some(psu) = supplies.next() else { return };
        // Only one addressed endpoint exists. Do not guess which supply it belongs to.
        // Optional telemetry must leave time for cooling and never hold up a rescue.
        if supplies.next().is_some()
            || reading.broken.is_some()
            || limit.remaining() < Duration::from_millis(250)
            || reading.channels.iter().any(|c| c.rpm.is_none_or(|v| v == 0))
            || (self.items.iter().any(|i| i.model.coolant()) && reading.coolant.is_none_or(|v| v >= *CRITICAL_COOLANT.start()))
        {
            return;
        }
        if let Err(e) = measure(wire, &limit.at_most(Duration::from_millis(80)), psu, &mut reading.others)
            && (e.is_lost() || e.fault == Fault::Stopped)
        {
            reading.broken = Some(e);
        }
    }
}
