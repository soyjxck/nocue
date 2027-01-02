// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::{
    OnceLock,
    atomic::{AtomicU8, Ordering},
};

use crate::cooling::FanMap;
use nocue_core::{
    device::{ChannelKind, CoolingChannel, DeviceError, DeviceResult, Duties, MIN_PUMP_PERCENT},
    option::{Choice, DeviceOption, OptionKind, OptionValue, Options},
};
use nocue_custody::Seat;

const GOODBYE: &str = "exitDuty";
const RANGE: std::ops::RangeInclusive<i32> = 60..=100;

pub(super) struct Control {
    pub seat: Seat,
    pub ports: FanMap,
    pub channels: Vec<CoolingChannel>,
    pub first_probe: OnceLock<usize>,
    roles: Vec<DeviceOption>,
    speed: AtomicU8,
}

impl Control {
    pub fn new(seat: Seat, ports: FanMap, mut channels: Vec<CoolingChannel>, options: &Options) -> Self {
        let mut roles = Vec::new();
        for index in 1..=6 {
            let id = format!("fan{index}.kind");
            let kind = OptionKind::Choice(vec![
                Choice { id: "unknown".into(), name: "Not sure (at least 50%, alarm if no speed signal)".into() },
                Choice { id: "fan".into(), name: "Fan".into() },
                Choice { id: "pump".into(), name: "Pump".into() },
            ]);
            let usual = OptionValue::Choice("unknown".into());
            let value = options.get(&id).filter(|v| kind.fits(v)).unwrap_or(&usual).clone();
            if matches!(&value, OptionValue::Choice(k) if k == "pump")
                && let Some(channel) = channels.iter_mut().find(|c| c.index == index)
            {
                channel.kind = ChannelKind::Pump;
                channel.name = format!("Pump {index}");
            }
            roles.push(DeviceOption {
                id,
                name: "What hangs here".into(),
                group: format!("Fan port {index}"),
                kind,
                value,
                usual,
                is_kept: false,
                reopens: true,
            });
        }
        let speed = match options.get(GOODBYE) {
            Some(OptionValue::Number(n)) if RANGE.contains(n) => *n as u8,
            _ => 100,
        };
        Self { seat, ports, channels, first_probe: OnceLock::new(), roles, speed: AtomicU8::new(speed) }
    }

    pub fn unidentified(&self, index: u8) -> bool {
        let Some(slot) = index.checked_sub(1) else { return false };
        self.channels.iter().any(|c| c.index == index) && self.roles.get(usize::from(slot)).is_some_and(|r| r.value == r.usual)
    }

    pub fn options(&self, list: &mut Vec<DeviceOption>) {
        list.push(DeviceOption {
            id: GOODBYE.into(),
            name: "Fan speed without noCUE".into(),
            group: "Cooling".into(),
            kind: OptionKind::Number { min: *RANGE.start(), max: *RANGE.end(), step: 1, unit: "%".into() },
            usual: OptionValue::Number(100),
            value: OptionValue::Number(self.speed.load(Ordering::Acquire).into()),
            is_kept: false,
            reopens: false,
        });
        list.extend(self.roles.iter().cloned());
    }

    pub fn change(&self, id: &str, value: &OptionValue) -> DeviceResult<()> {
        if id == GOODBYE
            && let OptionValue::Number(n) = value
            && RANGE.contains(n)
        {
            self.speed.store(*n as u8, Ordering::Release);
            return Ok(());
        }
        Err(DeviceError::not_allowed("Only the fan speed without noCUE can be changed here, from 60 to 100%."))
    }

    pub fn goodbye(&self) -> Duties {
        let speed = self.speed.load(Ordering::Acquire);
        self.channels.iter().map(|fan| (fan.index, if fan.kind == ChannelKind::Pump { 100 } else { speed })).collect()
    }

    /// Only a port explicitly identified as a fan may be stopped. The host must know
    /// the effective value when the default protection raises a request to 50%.
    pub fn duties(&self, requested: &Duties) -> DeviceResult<Duties> {
        let invalid = || DeviceError::not_allowed("Set every connected channel once, from 0 to 100%. Pumps need at least 50%.");
        if requested.len() != self.channels.len() {
            return Err(invalid());
        }
        let mut duties = Duties::new();
        for channel in &self.channels {
            let &percent = requested.get(&channel.index).filter(|&&v| v <= 100).ok_or_else(invalid)?;
            if channel.kind == ChannelKind::Pump && percent < MIN_PUMP_PERCENT {
                return Err(invalid());
            }
            let role = self.roles.get(usize::from(channel.index - 1)).map(|r| &r.value);
            let fan = matches!(role, Some(OptionValue::Choice(k)) if k == "fan");
            duties.insert(channel.index, if fan { percent } else { percent.max(MIN_PUMP_PERCENT) });
        }
        Ok(duties)
    }
}
