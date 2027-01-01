// SPDX-License-Identifier: GPL-3.0-or-later
// Linux drivers/hwmon/dme1737.c (GPL-2.0-or-later), show_pwm, set_pwm and dme1737_update_device.
//! Temporary SCH311x automatic PWM floor. Only a simulation is exposed to the Windows application.
use std::{fmt, time::Duration};

#[cfg(any(target_os = "linux", test))]
#[allow(dead_code, reason = "only the standalone helper writes to a driver, never this library")]
pub(crate) mod hwmon;

// The driver caches the configured duty **before** sending it to the chip. It refreshes only after > 1 second.
const REFRESH: Duration = Duration::from_millis(1250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Range,
    Access,
    Unsupported,
    Profile,
    Feedback,
    Changed,
    Readback,
    Handback,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Range => "Use 60 to 100 percent and 1 to 300 seconds.",
            Self::Access => "Could not access the selected fan controller. Check the device and permissions.",
            Self::Unsupported => "Only SCH311x platform devices with the dme1737 driver and PWM 1 to 3 are supported.",
            Self::Profile => "The header needs automatic control, a nonzero minimum, no ramp delay and a full-speed upper point.",
            Self::Feedback => "Check the fan speed, measured duty and temperature sensors before retrying.",
            Self::Changed => "The controller settings changed. Check the active fan curve.",
            Self::Readback => "The controller did not confirm the requested minimum.",
            Self::Handback => "Could not confirm the original automatic minimum. Check the controller before retrying.",
        })
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Profile {
    mode: u8,
    zones: u8,
    ramp_ms: u16,
    minimum: u8,
    low: u8,
    high: u8,
}

impl Profile {
    fn check(self) -> Result<(), Error> {
        // With automatic stop disabled the minimum follows point 1. Changing point 1 cannot disable automatic stop by itself.
        if self.mode != 2
            || !matches!(self.zones, 1 | 2 | 4 | 6 | 7)
            || self.ramp_ms != 0
            || self.low == 0
            || self.minimum != self.low
            || self.high != 255
        {
            return Err(Error::Profile);
        }
        Ok(())
    }

    fn raised(self, request: u8) -> Self {
        let low = self.low.max(request);
        Self { low, minimum: low, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Feedback {
    duty: u8,
    rpm: u16,
}

trait Channel {
    fn profile(&mut self) -> Result<Profile, Error>;
    fn feedback(&mut self, zones: u8) -> Result<Feedback, Error>;
    // Only the automatic curve's low point can be written. Never set a manual duty or change the mode.
    fn write_low(&mut self, value: u8) -> Result<(), Error>;
    fn wait(&mut self, duration: Duration);
}

fn sample(channel: &mut impl Channel, expected: Profile) -> Result<Feedback, Error> {
    let output = channel.feedback(expected.zones)?;
    if output.duty < expected.low || !(1..=30_000).contains(&output.rpm) {
        return Err(Error::Feedback);
    }
    if channel.profile()? != expected {
        return Err(Error::Changed);
    }
    Ok(output)
}

fn request(percent: u8, seconds: u16) -> Result<u8, Error> {
    if !(60..=100).contains(&percent) || !(1..=300).contains(&seconds) {
        return Err(Error::Range);
    }
    Ok((u16::from(percent) * 255).div_ceil(100) as u8)
}

#[derive(Debug, PartialEq, Eq)]
struct Report {
    original: Profile,
    requested: u8,
    applied: Profile,
    output: Feedback,
    restored: Profile,
}

fn hold(channel: &mut impl Channel, target: Profile, seconds: u16) -> Result<(Profile, Feedback), Error> {
    // Even the shortest boost must outlast the driver's cache. Check the fan throughout the timed period.
    let mut remaining = Duration::from_secs(u64::from(seconds)).max(REFRESH);
    loop {
        channel.wait(remaining.min(REFRESH));
        let applied = channel.profile()?;
        if applied != target {
            return Err(Error::Readback);
        }
        let output = sample(channel, target)?;
        remaining = remaining.saturating_sub(REFRESH);
        if remaining.is_zero() {
            return Ok((applied, output));
        }
    }
}

fn handback(channel: &mut impl Channel, target: Profile, original: Profile, failed: bool) -> Result<Profile, Error> {
    // A failed write may still have reached the chip. Re-read before any retry, including after a failed acknowledgement.
    for attempt in 0..3 {
        if failed || attempt > 0 {
            channel.wait(REFRESH);
        }
        match channel.profile() {
            Ok(current) if current == original => return Ok(current),
            Ok(current) if current != target => return Err(Error::Changed),
            Ok(_) if attempt < 2 => {
                let _ = channel.write_low(original.low);
            }
            _ => {}
        }
    }
    Err(Error::Handback)
}

fn boost(channel: &mut impl Channel, percent: u8, seconds: u16) -> Result<Report, Error> {
    let requested = request(percent, seconds)?;
    let original = channel.profile()?;
    original.check()?;
    sample(channel, original)?;
    channel.wait(REFRESH);
    let output = sample(channel, original)?;
    let target = original.raised(requested);
    if original == target {
        return Ok(Report { original, requested, applied: original, output, restored: original });
    }

    // Every path following a write, including a transport error, must try to return the header first.
    let result = channel.write_low(target.low).and_then(|()| hold(channel, target, seconds));
    let restored = handback(channel, target, original, result.is_err())?;
    let (applied, output) = result?;
    Ok(Report { original, requested, applied, output, restored })
}

/// Values read during a simulated boost. The floor and live duty can differ when the chip needs more airflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Simulation {
    pub original_raw: u8,
    pub requested_raw: u8,
    pub applied_raw: u8,
    pub restored_raw: u8,
}

struct Model(Profile);

impl Default for Model {
    fn default() -> Self {
        Self(Profile { mode: 2, zones: 2, ramp_ms: 0, minimum: 102, low: 102, high: 255 })
    }
}

impl Channel for Model {
    fn profile(&mut self) -> Result<Profile, Error> {
        Ok(self.0)
    }

    fn feedback(&mut self, _: u8) -> Result<Feedback, Error> {
        Ok(Feedback { duty: self.0.low, rpm: 1200 })
    }

    fn write_low(&mut self, value: u8) -> Result<(), Error> {
        self.0.low = value;
        self.0.minimum = value;
        Ok(())
    }

    fn wait(&mut self, _: Duration) {}
}

/// Run a complete request and handback on an in-memory SCH311x. This never opens a device or sleeps.
pub fn simulate(floor_percent: u8) -> Result<Simulation, Error> {
    let report = boost(&mut Model::default(), floor_percent, 5)?;
    Ok(Simulation {
        original_raw: report.original.low,
        requested_raw: report.requested,
        applied_raw: report.applied.low,
        restored_raw: report.restored.low,
    })
}

#[cfg(test)]
mod tests;
