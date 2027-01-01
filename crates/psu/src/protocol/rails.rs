// SPDX-License-Identifier: GPL-3.0-or-later
// Rail selection, LINEAR11 telemetry and critical values from Linux drivers/hwmon/corsair-psu.c,
// Wilken Gottwalt, GPL-2.0-or-later. Page reset from liquidctl driver/corsair_hid_psu.py,
// Jonas Malaco and contributors, GPL-3.0-or-later.
use nocue_core::{
    device::{DeviceResult, Measured},
    limit::Limit,
    sensor::SensorKind::{self, Current, Load, Power, Voltage},
};

use super::{TIME, Wire, conflict, reading};

struct Rail {
    page: u8,
    nominal: f64,
    key: &'static str,
    max_amps: f64,
    max_watts: f64,
}

const RAILS: [Rail; 3] = [
    Rail { page: 0, nominal: 12.0, key: "12v", max_amps: 200.0, max_watts: 2400.0 },
    Rail { page: 1, nominal: 5.0, key: "5v", max_amps: 60.0, max_watts: 300.0 },
    Rail { page: 2, nominal: 3.3, key: "3v3", max_amps: 60.0, max_watts: 300.0 },
];

impl Rail {
    fn reading(&self, id: &str, label: &str, kind: SensorKind, value: f64) -> Measured {
        reading(&format!("{}.{id}", self.key), &format!("+{} V {label}", self.nominal), kind, value)
    }
}

impl Wire {
    fn voltage(&self, rail: &Rail, limit: &Limit) -> DeviceResult<Option<f64>> {
        let Some(v) = self.value(0x8b, limit)? else { return Ok(None) };
        // These windows do not overlap. A recognisable voltage from another rail is
        // evidence of a different reader. Leave its page alone, even at the end of a group.
        match RAILS.iter().find(|r| (r.nominal * 0.8..=r.nominal * 1.2).contains(&v)) {
            Some(r) if r.page == rail.page => Ok(Some(v)),
            Some(_) => Err(conflict()),
            None => Ok(None),
        }
    }

    fn on_rail<T>(&self, rail: &Rail, limit: &Limit, read: impl FnOnce(&Limit) -> DeviceResult<T>) -> DeviceResult<Option<(f64, T)>> {
        // PAGE is global. A read echoes only the register. Hold Corsair's guard across the whole group,
        // never flush between packets (a foreign PAGE reply is evidence of a race), and check the
        // voltage at BOTH ends in case a non-cooperating reader switched rails. There is no documented
        // way to read the previous page. Leave page zero as liquidctl does, unless the wire was lost or contested.
        let _guard = self.turn(limit)?;
        let limit = &limit.at_most(TIME);
        self.quiet(limit)?;
        self.exchange([2, 0, rail.page], limit)?;
        let first = self.voltage(rail, limit)?;
        let value = read(limit)?;
        let last = self.voltage(rail, limit)?;
        if rail.page != 0 {
            self.exchange([2, 0, 0], limit)?;
        }
        self.quiet(limit)?;
        Ok(first.zip(last).map(|(voltage, _)| (voltage, value)))
    }

    pub(super) fn rails(&self, readings: &mut Vec<Measured>, limit: &Limit) -> DeviceResult<()> {
        for rail in &RAILS {
            let sample = self.on_rail(rail, limit, |limit| Ok((self.value(0x8c, limit)?, self.value(0x96, limit)?)))?;
            let Some((volts, (amps, watts))) = sample else { continue };
            readings.push(rail.reading("voltage", "voltage", Voltage, volts));
            if let Some(a) = amps.filter(|v| (0.0..=rail.max_amps).contains(v)) {
                readings.push(rail.reading("current", "current", Current, a));
            }
            if let Some(w) = watts.filter(|v| (0.0..=rail.max_watts).contains(v)) {
                readings.push(rail.reading("power", "power", Power, w));
            }
        }
        Ok(())
    }

    // A separate, bounded pass keeps a silent limit register from losing the main readings.
    // Compare with the voltage and current shown for this poll. Never cache a protection value.
    pub(super) fn rail_limits(&self, readings: &mut Vec<Measured>, limit: &Limit) -> DeviceResult<()> {
        for rail in &RAILS {
            let measured = |quantity: &str| {
                let id = format!("{}.{quantity}", rail.key);
                readings.iter().find(|m| m.id == id).map(|m| m.value)
            };
            let Some(volts) = measured("voltage") else { continue };
            let amps = measured("current");
            let limits =
                self.on_rail(rail, limit, |limit| Ok((self.value(0x44, limit)?, self.value(0x40, limit)?, self.value(0x46, limit)?)))?;
            let Some((_, (low, high, current))) = limits else { continue };
            // Firmware limits can be far outside the live voltage windows (e.g. 8.41–15.59 V
            // on the HX850i). These bounds reject implausible replies, never set a threshold.
            let low = low.filter(|v| (rail.nominal * 0.5..rail.nominal).contains(v));
            let high = high.filter(|v| *v > rail.nominal && *v <= rail.nominal * 1.5);
            if let Some(v) = low {
                readings.push(rail.reading("voltage.low", "low voltage limit", Voltage, v));
            }
            if let Some(v) = high {
                readings.push(rail.reading("voltage.high", "high voltage limit", Voltage, v));
            }
            if let (Some(lo), Some(hi)) = (low, high) {
                readings.push(rail.reading("voltage.margin", "voltage margin", Voltage, (volts - lo).min(hi - volts)));
            }
            if let Some(max) = current.filter(|v| (1.0..=rail.max_amps).contains(v)) {
                readings.push(rail.reading("current.high", "current limit", Current, max));
                if let Some(a) = amps {
                    readings.push(rail.reading("current.load", "current vs limit", Load, 100.0 * a / max));
                }
            }
        }
        Ok(())
    }
}
