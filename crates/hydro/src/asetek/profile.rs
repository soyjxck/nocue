// SPDX-License-Identifier: GPL-3.0-or-later
// liquidctl liquidctl/driver/{asetek,asetek_pro}.py, _prepare_profile,
// set_speed_profile, pump levels and modes (GPL-3.0-or-later).
// OpenCorsairLink include/protocol/asetek.h and protocol/{asetek,asetekpro}/{fan,pump}.c,
// performance code, curve layout and pump mode readback (GPL-2.0-or-later).
use std::collections::BTreeMap;

use nocue_core::{
    config::CurvePoint,
    cooling::OwnRule,
    device::{DeviceError, DeviceResult, MIN_PUMP_PERCENT},
    limit::Limit,
};

use super::{Connection, Protocol, Protocol::Pro, unexpected};
use crate::cooling::{CRITICAL, validate};

// Percentages are names for discrete settings, never tachometer estimates.
// PRO has Quiet, Balanced and Performance. 690LC has 17 codes with inclusive
// endpoints. Do not copy liquidctl's off-by-one at 100% (0x43) or the 0x28
// Quiet setting of OpenCorsairLink, which is below liquidctl's minimum.
const PRO: [u8; 3] = [50, 75, 100];
const LC: [u8; 17] = [50, 53, 56, 59, 62, 65, 68, 71, 75, 78, 81, 84, 87, 90, 93, 96, 100];

impl Protocol {
    pub(super) fn fans(self) -> u8 {
        if let Pro(n) = self { n } else { 1 }
    }

    pub(super) fn points(self) -> usize {
        if matches!(self, Pro(_)) { 7 } else { 6 }
    }

    pub(super) fn steps(self) -> &'static [u8] {
        if matches!(self, Pro(_)) { &PRO } else { &LC }
    }

    fn check_curve(self, points: &[CurvePoint], minimum: u8) -> DeviceResult<()> {
        if points.len() > self.points() {
            return Err(DeviceError::not_allowed(format!("Use at most {} points for a Hydro curve.", self.points())));
        }
        validate(points, minimum)
            .map_err(|_| DeviceError::not_allowed("Use rising Hydro curves reaching 100% by 60 °C. Keep the pump at 50% or higher."))
    }

    fn pump(self, rule: &OwnRule) -> DeviceResult<u8> {
        let wanted = match rule {
            OwnRule::Fixed(p) if (MIN_PUMP_PERCENT..=100).contains(p) => *p,
            OwnRule::Fixed(_) => return Err(DeviceError::not_allowed("Set the Hydro pump between 50% and 100%.")),
            OwnRule::Curve(points) => {
                // A pump cannot follow a curve if the program disappears.
                self.check_curve(points, MIN_PUMP_PERCENT)?;
                100
            }
        };
        let step = self.steps().iter().position(|&p| p >= wanted).ok_or_else(invalid)?;
        Ok(if matches!(self, Pro(_)) { step as u8 } else { 0x32 + step as u8 })
    }

    fn fan(self, fan: u8, rule: &OwnRule) -> DeviceResult<Vec<u8>> {
        let fixed;
        let points = match rule {
            OwnRule::Curve(points) => points.as_slice(),
            OwnRule::Fixed(p) => {
                // Never issue an override. Even a flat request must ramp to
                // full speed on hot coolant without a running service.
                fixed = [CurvePoint::new(0.0, *p), CurvePoint::new(59.0, *p), CurvePoint::new(60.0, 100)];
                &fixed
            }
        };
        self.check_curve(points, 0)?;
        let mut pairs = Vec::with_capacity(self.points());
        for point in points {
            // Round a rise earlier. Keep the higher duty at a shared degree.
            let temp = point.temperature as u8;
            if pairs.last().is_some_and(|&(t, _)| t == temp) {
                pairs.pop();
            }
            pairs.push((temp, point.percent));
            if point.percent == 100 {
                break;
            }
        }
        pairs.resize(self.points(), (CRITICAL, 100));
        let mut request = if matches!(self, Pro(_)) { vec![0x40, fan] } else { vec![0x11, 0] };
        request.extend(pairs.iter().map(|&(t, _)| t));
        request.extend(pairs.iter().map(|&(_, p)| p));
        Ok(request)
    }
}

fn invalid() -> DeviceError {
    DeviceError::not_allowed("Set the Hydro pump and every fan together.")
}

pub(super) struct Profile {
    pub pump: u8,
    fans: Vec<Vec<u8>>,
}

impl Profile {
    pub fn full(protocol: Protocol) -> DeviceResult<Self> {
        Self::new(protocol, &(0..=protocol.fans()).map(|index| (index, OwnRule::Fixed(100))).collect())
    }

    pub fn new(protocol: Protocol, rules: &BTreeMap<u8, OwnRule>) -> DeviceResult<Self> {
        if rules.len() != usize::from(protocol.fans()) + 1 {
            return Err(invalid());
        }
        let rule = |index| rules.get(&index).ok_or_else(invalid);
        let pump = protocol.pump(rule(0)?)?;
        let fans = (0..protocol.fans()).map(|i| protocol.fan(i, rule(i + 1)?)).collect::<DeviceResult<_>>()?;
        Ok(Self { pump, fans })
    }

    fn set_pump(&self, wire: &Connection, limit: &Limit) -> DeviceResult<()> {
        if matches!(wire.protocol, Pro(_)) {
            // The pump write returns a header only (liquidctl PR 234).
            // Independently ask which pump mode actually took effect.
            wire.pro(&[0x32, self.pump], 3, limit)?;
            if wire.pump_mode(limit)? != self.pump {
                return Err(unexpected());
            }
        } else {
            wire.check690(&wire.exchange(&[0x13, self.pump], 32, limit)?)?;
        }
        Ok(())
    }

    pub fn apply(&self, wire: &Connection, previous: Option<u8>, limit: &Limit) -> DeviceResult<()> {
        // Start at maximum pump speed. Raise it before a fan change, but
        // never lower it until every new fan curve has been acknowledged.
        // Each packet stands on its own if the next one never arrives.
        let raise = previous.is_none_or(|old| self.pump > old);
        if raise {
            self.set_pump(wire, limit)?;
        }
        for request in &self.fans {
            if matches!(wire.protocol, Pro(_)) {
                wire.pro(request, 3, limit)?;
            } else {
                wire.check690(&wire.exchange(request, 32, limit)?)?;
            }
        }
        if !raise {
            self.set_pump(wire, limit)?;
        }
        Ok(())
    }
}

impl Connection {
    pub(super) fn pump_mode(&self, limit: &Limit) -> DeviceResult<u8> {
        let mode = self.pro(&[0x33], 4, limit)?[3];
        if usize::from(mode) >= PRO.len() {
            return Err(unexpected());
        }
        Ok(mode)
    }
}
