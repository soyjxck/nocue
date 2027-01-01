// SPDX-License-Identifier: GPL-3.0-or-later
// Linux drivers/hwmon/corsair-psu.c (corsairpsu_usb_cmd, corsairpsu_request), Wilken Gottwalt, GPL-2.0-or-later.
// liquidctl driver/corsair_hid_psu.py (_get_status_directly), Jonas Malaco and contributors, GPL-3.0-or-later.
// OpenLinkHub src/devices/psuhid/psuhid.go (getProductData, getDeviceData), Nikola Jurkovic, GPL-3.0-or-later.
// Windows guard from OpenRGB Controllers/CorsairController/CorsairDeviceGuard.cpp, GPL-2.0-or-later.
// Apart from reads, only passing commands are sent: the wake-up handshake and page selection.
// Neither the kernel nor liquidctl establishes that iCUE takes this mutex across a rail selection
// and its reads. A silent page change and change back between the two voltage reads is undetectable.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use nocue_core::{
    device::{DeviceError, DeviceResult, Fault, Measured},
    hid::{HidConnection, HidInfo},
    limit::Limit,
    sensor::SensorKind::{Current, Load, Power, Speed, Switch, Temperature, Voltage},
};
use nocue_hid::{Guard, SharedMutex};

use crate::data::{Model, add_max_temperature, linear11, reading};

const SIZE: usize = 65; // 64 bytes plus Windows' zero report ID.
const TIME: Duration = Duration::from_millis(250);
const RAILS: [(u8, f64, &str); 3] = [(0, 12.0, "12v"), (1, 5.0, "5v"), (2, 3.3, "3v3")];

pub(super) fn usable(info: &HidInfo) -> bool {
    info.input_len == SIZE && info.output_len == SIZE
}

pub(super) struct Wire {
    hid: Box<dyn HidConnection>,
    mutex: Arc<SharedMutex>,
    closed: AtomicBool,
}

fn conflict() -> DeviceError {
    DeviceError::bad_reply("Unexpected power supply reply. Close other monitoring programs and try again.")
}

impl Wire {
    pub fn new(hid: Box<dyn HidConnection>, mutex: Arc<SharedMutex>) -> Self {
        Self { hid, mutex, closed: AtomicBool::new(false) }
    }

    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.hid.close();
        }
    }

    fn check(&self, limit: &Limit) -> DeviceResult<()> {
        if self.closed.load(Ordering::Acquire) { Err(DeviceError::lost("The power supply is disconnected.")) } else { limit.check() }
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

    pub fn init(&self, limit: &Limit) -> DeviceResult<()> {
        if !usable(self.hid.info()) {
            return Err(DeviceError::bad_reply("Unexpected power supply report size."));
        }
        let _guard = self.turn(limit)?;
        self.quiet(limit)?;
        // Only the wake-up handshake from corsairpsu_init. liquidctl.initialize also changes OCP and fan control.
        self.exchange([0xfe, 3, 0], limit)?;
        self.quiet(limit)
    }

    fn exchange(&self, command: [u8; 3], limit: &Limit) -> DeviceResult<Option<[u8; 2]>> {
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
        Ok(Some([reply[3], reply[4]]))
    }

    fn value(&self, reg: u8, limit: &Limit) -> DeviceResult<Option<f64>> {
        Ok(self.exchange([3, reg, 0], limit)?.map(linear11))
    }

    fn voltage(&self, page: u8, limit: &Limit) -> DeviceResult<Option<f64>> {
        let Some(v) = self.value(0x8b, limit)? else { return Ok(None) };
        // These windows do not overlap. A recognisable voltage from another rail is
        // evidence of a different reader. Leave its page alone, even at the end of a group.
        match RAILS.iter().find(|&&(_, nominal, _)| (nominal * 0.8..=nominal * 1.2).contains(&v)) {
            Some(&(p, _, _)) if p == page => Ok(Some(v)),
            Some(_) => Err(conflict()),
            None => Ok(None),
        }
    }

    fn rail(&self, page: u8, nominal: f64, key: &str, measurements: &mut Vec<Measured>, limit: &Limit) -> DeviceResult<()> {
        // PAGE is global. A read echoes only the register. Hold Corsair's guard across the whole group,
        // never flush between packets (a foreign PAGE reply is evidence of a race), and check the
        // voltage at BOTH ends in case a non-cooperating reader switched rails. There is no documented
        // way to read the previous page. Leave page zero as liquidctl does, unless the wire was lost or contested.
        let _guard = self.turn(limit)?;
        let limit = &limit.at_most(TIME);
        self.quiet(limit)?;
        self.exchange([2, 0, page], limit)?;
        let volts = self.voltage(page, limit)?;
        let amps = self.value(0x8c, limit)?;
        let watts = self.value(0x96, limit)?;
        let check = self.voltage(page, limit)?;
        if page != 0 {
            self.exchange([2, 0, 0], limit)?;
        }
        self.quiet(limit)?;
        if let (Some(v), Some(_)) = (volts, check) {
            let mut add =
                |id, label, kind, value| measurements.push(reading(&format!("{key}.{id}"), &format!("+{nominal} V {label}"), kind, value));
            add("voltage", "voltage", Voltage, v);
            if let Some(a) = amps.filter(|v| (0.0..=if page == 0 { 200.0 } else { 60.0 }).contains(v)) {
                add("current", "current", Current, a);
            }
            if let Some(w) = watts.filter(|v| (0.0..=if page == 0 { 2400.0 } else { 300.0 }).contains(v)) {
                add("power", "power", Power, w);
            }
        }
        Ok(())
    }

    fn status(&self, readings: &mut Vec<Measured>, limit: &Limit) -> DeviceResult<()> {
        let _guard = self.turn(limit)?;
        self.quiet(limit)?;
        // 0x3b can hold an old request while the PSU follows its own plan. Check the
        // mode on both sides of a fixed request before showing either reading.
        let (mode, duty) = match self.value(0xf0, limit)? {
            Some(0.0) => (Some(0.0), None),
            Some(1.0) => {
                let duty = self.value(0x3b, limit)?;
                match self.value(0xf0, limit)? {
                    Some(1.0) => (Some(1.0), duty.filter(|d| (0.0..=100.0).contains(d))),
                    _ => (None, None),
                }
            }
            _ => (None, None),
        };
        self.quiet(limit)?;
        if let Some(manual) = mode {
            readings.push(reading("fan.manual", "Manual fan control", Switch, manual));
        }
        if let Some(percent) = duty {
            readings.push(reading("fan.duty", "Requested fan duty", Load, percent));
        }
        // OCP mode is a byte, not LINEAR11. A supply switching modes can
        // return an undefined value. Only accept liquidctl's two known codes.
        let ocp = self.exchange([3, 0xd8, 0], limit)?;
        self.quiet(limit)?;
        if let Some([mode @ (1 | 2), _]) = ocp {
            readings.push(reading("ocp.multi", "Multi-rail +12 V OCP", Switch, f64::from(mode == 2)));
        }
        Ok(())
    }

    pub fn read(&self, model: &Model, limit: &Limit) -> DeviceResult<Vec<Measured>> {
        let result = self.sample(model, limit);
        if result.as_ref().is_err_and(DeviceError::is_lost) {
            self.close();
        }
        result
    }

    fn sample(&self, model: &Model, limit: &Limit) -> DeviceResult<Vec<Measured>> {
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
            add(0x90, "fan.rpm", "Fan speed", Speed, 0.0, 10000.0)?;
            let output = add(0xee, "power.out", "Total output power", Power, 0.0, model.watts * 1.5)?;
            self.quiet(limit)?;
            // Use the PSU's total, as the rails are sampled at different times. Short peaks can exceed the rating.
            if let Some(watts) = output {
                readings.push(reading("power.rated", "Rated power", Power, model.watts));
                readings.push(reading("load", "Output load", Load, 100.0 * watts / model.watts));
            }
            model.estimates(mains, output, &mut readings);
        }
        for (page, nominal, key) in RAILS {
            self.rail(page, nominal, key, &mut readings, limit)?;
        }
        add_max_temperature(&mut readings);
        if readings.is_empty() {
            return Err(DeviceError::bad_reply("The power supply returned no usable readings."));
        }
        // Optional registers come last. A silent register must not hide the
        // temperature used by a case fan. Stop, loss and contested replies still abort.
        if limit.remaining() >= TIME {
            match self.status(&mut readings, &limit.at_most(TIME)) {
                Err(e) if e.fault == Fault::Timeout => self.check(limit)?,
                result => result?,
            }
        }
        Ok(readings)
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.close();
    }
}
