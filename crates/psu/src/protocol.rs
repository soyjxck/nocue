// SPDX-License-Identifier: GPL-3.0-or-later
// Linux drivers/hwmon/corsair-psu.c (corsairpsu_usb_cmd, corsairpsu_request), Wilken Gottwalt, GPL-2.0-or-later.
// liquidctl driver/corsair_hid_psu.py (_get_status_directly), Jonas Malaco and contributors, GPL-3.0-or-later.
// OpenLinkHub src/devices/psuhid/psuhid.go (getProductData, getDeviceData), Nikola Jurkovic, GPL-3.0-or-later.
// Windows guard from OpenRGB Controllers/CorsairController/CorsairDeviceGuard.cpp, GPL-2.0-or-later.
// A poll may only raise a duty after a one-shot live consent. See fan.rs.
// Neither the kernel nor liquidctl establishes that iCUE takes this mutex across a rail selection
// and its reads. A silent page change and change back between the two voltage reads is undetectable.
use std::{
    sync::{
        Arc, Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use nocue_core::{
    device::{DeviceError, DeviceResult, Fault, Measured},
    hid::{HidConnection, HidInfo},
    limit::Limit,
    option::Options,
    sensor::SensorKind::{Current, Power, Speed, Switch, Temperature, Voltage},
};
use nocue_hid::{Guard, SharedMutex};

use crate::{
    curve::Curve,
    data::{Model, add_load, add_max_temperature, linear11, reading},
};

mod fan;
mod rails;
pub(super) use fan::FAN_ACTION;

const SIZE: usize = 65; // 64 bytes plus Windows' zero report ID.
const TIME: Duration = Duration::from_millis(250);
// Leave room for a timed-out optional request to return the primary readings to the caller.
const OPTIONAL_WINDOW: Duration = TIME.saturating_add(Duration::from_millis(20));
const MAX_RPM: f64 = 10000.0;

pub(super) struct Poll {
    pub rails: bool,
    pub limits: bool,
    pub check_fan: bool,
}

pub(super) fn usable(info: &HidInfo) -> bool {
    info.input_len == SIZE && info.output_len == SIZE
}

pub(super) struct Wire {
    hid: Box<dyn HidConnection>,
    mutex: Arc<SharedMutex>,
    closed: AtomicBool,
    fan: Option<fan::Actions>,
    curve: Mutex<Curve>,
    sequence: Mutex<()>,
}

fn conflict() -> DeviceError {
    DeviceError::bad_reply("Unexpected power supply reply. Close other monitoring programs and try again.")
}

impl Wire {
    pub fn new(hid: Box<dyn HidConnection>, mutex: Arc<SharedMutex>) -> Self {
        Self { hid, mutex, closed: AtomicBool::new(false), fan: None, curve: Mutex::default(), sequence: Mutex::new(()) }
    }

    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.hid.close();
        }
    }

    pub fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) { Err(DeviceError::lost("The power supply is disconnected.")) } else { limit.check() }
    }

    // Hold only the local lock across a complete poll. The shared Corsair
    // mutex is still released between independent groups of exchanges.
    // This prevents applying a sample from before an edit or arming action.
    fn sequence(&self, limit: &Limit) -> DeviceResult<MutexGuard<'_, ()>> {
        loop {
            match self.sequence.try_lock() {
                Ok(guard) => {
                    self.check(limit).inspect_err(|_| self.retire_fan())?;
                    return Ok(guard);
                }
                Err(TryLockError::WouldBlock) => {
                    self.check(limit)?;
                    std::thread::sleep(limit.remaining().min(Duration::from_millis(1)));
                }
                Err(TryLockError::Poisoned(_)) => {
                    self.close();
                    return Err(DeviceError::lost("A power supply operation was interrupted. Reconnect to check the fan."));
                }
            }
        }
    }

    fn turn(&self, limit: &Limit) -> DeviceResult<Guard<'_>> {
        self.check(limit)?;
        let guard = self.mutex.acquire(TIME, limit, &self.closed)?;
        self.check(limit)?;
        guard.ok_or_else(|| DeviceError::timeout("The power supply is busy. Close other monitoring programs and try again."))
    }

    // Windows broadcasts replies. Do not start selecting pages on a PSU that somebody else is polling.
    // A second reply after our last one can also be a delayed duplicate with the same echo.
    fn quiet(&self, limit: &Limit) -> DeviceResult<()> {
        self.check(limit)?;
        match self.hid.read(&mut [0; SIZE], &limit.at_most(Duration::from_millis(1))) {
            Err(e) if e.fault == Fault::Timeout => self.check(limit),
            Err(e) => Err(e),
            Ok(_) => {
                self.check(limit)?;
                self.hid.discard_input()?;
                Err(conflict())
            }
        }
    }

    pub fn init(&mut self, model: &Model, unique: bool, options: &Options, limit: &Limit) -> DeviceResult<()> {
        if !usable(self.hid.info()) {
            return Err(DeviceError::bad_reply("Unexpected power supply report size."));
        }
        let reply = {
            let _guard = self.turn(limit)?;
            self.quiet(limit)?;
            // Only the wake-up handshake from corsairpsu_init. liquidctl.initialize also changes OCP and fan control.
            let reply = self.report([0xfe, 3, 0], limit)?.ok_or_else(conflict)?;
            self.quiet(limit)?;
            reply
        };
        if unique {
            self.fan = fan::Actions::for_supply(model, &reply[3..]);
        }
        self.curve = Mutex::new(Curve::saved(options));
        Ok(())
    }

    fn exchange(&self, command: [u8; 3], limit: &Limit) -> DeviceResult<Option<[u8; 2]>> {
        Ok(self.report(command, limit)?.map(|reply| [reply[3], reply[4]]))
    }

    fn report(&self, command: [u8; 3], limit: &Limit) -> DeviceResult<Option<[u8; SIZE]>> {
        let limit = limit.at_most(TIME);
        let mut request = [0; SIZE];
        request[1..4].copy_from_slice(&command);
        self.check(&limit)?;
        self.hid.write(&request, &limit)?;
        self.check(&limit)?;
        let mut reply = [0; SIZE];
        let count = self.hid.read(&mut reply, &limit)?;
        self.check(&limit)?;
        if count != SIZE || reply[..2] != request[..2] {
            return Err(conflict());
        }
        // The kernel driver documents 03 00 for an unsupported read (notably READ_IIN on older models).
        if command[0] == 3 && reply[2] == 0 {
            return Ok(None);
        }
        if reply[2] != command[1] {
            return Err(conflict());
        }
        Ok(Some(reply))
    }

    fn value(&self, reg: u8, limit: &Limit) -> DeviceResult<Option<f64>> {
        Ok(self.exchange([3, reg, 0], limit)?.map(linear11))
    }

    fn status(&self, readings: &mut Vec<Measured>, check_fan: bool, limit: &Limit) -> DeviceResult<fan::Sample> {
        let _guard = self.turn(limit)?;
        self.quiet(limit)?;
        let fan = self.fan_status(check_fan, limit)?;
        fan.add_readings(readings);
        // OCP mode is a byte, not LINEAR11. A supply switching modes can
        // return an undefined value. Only accept liquidctl's two known codes.
        let ocp = self.exchange([3, 0xd8, 0], limit)?;
        self.quiet(limit)?;
        if let Some([mode @ (1 | 2), _]) = ocp {
            readings.push(reading("ocp.multi", "Multi-rail +12 V OCP", Switch, f64::from(mode == 2)));
        }
        Ok(fan)
    }

    pub fn read(&self, model: &Model, poll: Poll, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let _sequence = self.sequence(limit)?;
        let result = self.sample(model, poll, limit);
        if let Err(error) = &result {
            self.retire_fan();
            if error.is_lost() {
                self.close();
            }
        }
        result
    }

    fn sample(&self, model: &Model, mut poll: Poll, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let mut readings = Vec::new();
        {
            let _guard = self.turn(limit)?;
            let limit = &limit.at_most(TIME);
            self.quiet(limit)?;
            let mut add = |reg, id, name, kind, min, max| -> DeviceResult<Option<f64>> {
                let value = self.value(reg, limit)?.filter(|v| (min..=max).contains(v));
                if let Some(v) = value {
                    readings.push(reading(id, name, kind, v));
                }
                Ok(value)
            };
            let mains = add(0x88, "voltage.in", "Input voltage", Voltage, 70.0, 300.0)?;
            add(0x89, "current.in", "Input current", Current, 0.0, 30.0)?;
            add(0x8d, "temperature.vrm", "VRM temperature", Temperature, 1.0, 150.0)?;
            add(0x8e, "temperature.case", "PSU case temperature", Temperature, 1.0, 125.0)?;
            add(0x90, "fan.rpm", "Fan speed", Speed, 0.0, MAX_RPM)?;
            let output = add(0xee, "power.out", "Total output power", Power, 0.0, model.watts * 1.5)?;
            self.quiet(limit)?;
            add_load(&mut readings, model.watts);
            model.estimates(mains, output, &mut readings);
        }
        if poll.rails {
            self.rails(&mut readings, limit)?;
        }
        add_max_temperature(&mut readings);
        if readings.is_empty() {
            return Err(DeviceError::bad_reply("The power supply returned no usable readings."));
        }
        let curve = self.curve.lock().map_err(|_| conflict())?.clone();
        let spinning = readings.iter().any(|m| m.id == "fan.rpm" && m.value > 0.0);
        let target = curve.preview(&mut readings).filter(|_| spinning);
        poll.check_fan |= self.fan.is_some() && curve.enabled();
        // A silent optional register must not hide the temperature used by
        // a case fan. Stop, loss and contested replies still abort.
        let sample = match self.optional(poll, &mut readings, limit) {
            Ok(status) => status,
            Err(error) if error.fault == Fault::Timeout => {
                self.check(limit)?;
                None
            }
            Err(error) => return Err(error),
        };
        self.follow_curve(sample, &curve, target, &mut readings, limit)?;
        Ok(readings)
    }

    fn optional(&self, poll: Poll, readings: &mut Vec<Measured>, limit: &Limit) -> DeviceResult<Option<fan::Sample>> {
        if limit.remaining() < OPTIONAL_WINDOW {
            self.check(limit)?;
            return Ok(None);
        }
        let sample = self.status(readings, poll.check_fan, &limit.at_most(TIME))?;
        if poll.rails && poll.limits && limit.remaining() >= OPTIONAL_WINDOW {
            self.rail_limits(readings, &limit.at_most(TIME))?;
        }
        Ok(Some(sample))
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.close();
    }
}
