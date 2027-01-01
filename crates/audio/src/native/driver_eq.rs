// SPDX-License-Identifier: GPL-3.0-or-later
//! Temporary stereo EQ on a single, explicitly selected Windows render path.
//! Only the standard, per-channel KS equalizer control is eligible.
mod ks;
mod path;

use nocue_headset::equalizer::FREQUENCIES;

const DB: i32 = 65_536;
const CHANGED: &str = "The playback path or driver EQ changed. Check the settings before trying again.";
const UNSUPPORTED: &str = "The driver did not report a supported stereo EQ range. Try a different output.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    min: i32,
    max: i32,
    step: i32,
}

impl Range {
    fn accepts(self, level: i32) -> bool {
        self.step > 0 && (self.min..=self.max).contains(&level) && (i64::from(level) - i64::from(self.min)) % i64::from(self.step) == 0
    }
}

// Keep both original descriptors in the snapshot. A driver can change one
// channel's limits without changing the levels that both channels accept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StereoRange {
    channels: [Range; 2],
    step: i32,
}

impl StereoRange {
    fn new(channels: [Range; 2]) -> Result<Self, String> {
        if channels.iter().any(|r| r.min >= 0 || !r.accepts(0) || !r.accepts(r.max)) {
            return Err(UNSUPPORTED.into());
        }
        // Both grids include zero. Their common step is the least common
        // multiple in the driver's integer units, before conversion to dB.
        let [left, right] = channels;
        let (mut a, mut b) = (left.step, right.step);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let step = (left.step / a).checked_mul(right.step).ok_or(UNSUPPORTED)?;
        let range = Self { channels, step };
        if !range.accepts(-step) {
            return Err("The two channels have no common EQ cut. Try a different output.".into());
        }
        Ok(range)
    }

    fn accepts(self, level: i32) -> bool {
        self.channels.iter().all(|r| r.accepts(level))
    }

    fn limits(self) -> String {
        let [left, right] = self.channels;
        // Round the lower bound toward zero to stay within both ranges.
        let min = left.min.max(right.min).max(-36 * DB) / self.step * self.step;
        if min == 0 {
            return "Only a flat preset fits both channels.".into();
        }
        format!("Both channels can use {} to 0 dB in {} dB steps.", decibels(min), decibels(self.step))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    hz: Vec<u32>,
    levels: [Vec<i32>; 2],
    range: StereoRange,
    uniform: bool,
}

impl State {
    fn restorable(&self) -> Result<(), String> {
        let [left, right] = &self.levels;
        if left != right || left.len() != self.hz.len() || left.iter().any(|&v| v > 0 || v == i32::MIN || !self.range.accepts(v)) {
            return Err("The existing EQ has mismatched channels, boost or unsupported levels. Check the device's EQ settings.".into());
        }
        Ok(())
    }
}

trait Driver {
    // Read the channel about to be changed last to minimise the window
    // between its level check and the write.
    fn read(&self, last_channel: usize) -> Result<State, String>;
    fn write(&self, channel: usize, levels: &[i32]) -> Result<(), String>;
}

// Map the ten preset points to the actual band centres in log-frequency space.
// Keep the end gains outside the preset span. Round towards attenuation and
// refuse out-of-range values instead of relying on a driver's silent clamping.
fn curve(gains: [f64; 10], hz: &[u32], range: StereoRange) -> Result<Vec<i32>, String> {
    if !gains.iter().all(|gain| (-36.0..=0.0).contains(gain)) || !range.accepts(0) {
        return Err("This driver EQ requires a preset with no boost and a range that includes flat.".into());
    }
    hz.iter()
        .map(|&frequency| {
            let mut points = FREQUENCIES.into_iter().zip(gains);
            let (mut previous, mut db) = points.next().ok_or(UNSUPPORTED)?;
            for (next, gain) in points {
                if frequency <= previous {
                    break;
                }
                if frequency < next {
                    let fraction = (f64::from(frequency) / f64::from(previous)).ln() / (f64::from(next) / f64::from(previous)).ln();
                    db += (gain - db) * fraction;
                    break;
                }
                (previous, db) = (next, gain);
            }
            let step = f64::from(range.step);
            let raw = (db * f64::from(DB) / step).floor() * step;
            if !(-36.0 * f64::from(DB)..=0.0).contains(&raw) || !range.accepts(raw as i32) {
                return Err(format!("This preset exceeds the driver's EQ range. {} Try a smaller cut.", range.limits()));
            }
            Ok(raw as i32)
        })
        .collect()
}

fn decibels(level: i32) -> String {
    let db = f64::from(level) / f64::from(DB);
    // Five places distinguish even adjacent 1/65536 dB steps.
    if (i64::from(level) * 100) % i64::from(DB) == 0 { format!("{db:.2}") } else { format!("{db:.5}").trim_end_matches('0').to_owned() }
}

fn display(hz: &[u32], levels: &[i32]) -> String {
    hz.iter()
        .zip(levels)
        .map(|(freq, &level)| if level == i32::MIN { format!("{freq} Hz muted") } else { format!("{freq} Hz {} dB", decibels(level)) })
        .collect::<Vec<_>>()
        .join(", ")
}

struct Session<'a> {
    device: &'a dyn Driver,
    original: State,
    requested: Vec<i32>,
    pending: Vec<usize>,
}

impl Session<'_> {
    fn apply(&mut self) -> Result<(), String> {
        let mut expected = self.original.clone();
        for channel in 0..if expected.uniform { 1 } else { 2 } {
            if self.device.read(channel)? != expected {
                return Err(CHANGED.into());
            }
            // Even a failed SET may have had an effect. Only the exact vector
            // we requested can be rolled back, never a clamped or unknown one.
            self.pending.push(channel);
            self.device.write(channel, &self.requested)?;
            if expected.uniform {
                expected.levels.fill(self.requested.clone());
            } else {
                expected.levels[channel].clone_from(&self.requested);
            }
            if self.device.read(channel)? != expected {
                return Err("The driver did not confirm the requested EQ levels.".into());
            }
        }
        Ok(())
    }

    fn restore_one(&self, channel: usize) -> Result<(), String> {
        let mut current = self.device.read(channel)?;
        if current.hz != self.original.hz
            || current.uniform != self.original.uniform
            || current.range != self.original.range
            || (current.uniform && current.levels[0] != current.levels[1])
        {
            return Err(CHANGED.into());
        }
        if current.levels[channel] == self.original.levels[channel] {
            return Ok(());
        }
        // KS has no compare-and-set. Re-read directly before writing, keeping
        // any independent channel another client edited exactly as found.
        if current.levels[channel] != self.requested {
            return Err(CHANGED.into());
        }
        self.device.write(channel, &self.original.levels[channel])?;
        if current.uniform {
            current.levels.clone_from(&self.original.levels);
        } else {
            current.levels[channel].clone_from(&self.original.levels[channel]);
        }
        if self.device.read(channel)? != current {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    fn restore(&mut self) -> Result<(), String> {
        let mut result = Ok(());
        while let Some(channel) = self.pending.pop() {
            if let Err(error) = self.restore_one(channel) {
                result = Err(format!("Could not confirm restoration of the original driver EQ. {error} Check the device's EQ settings."));
            }
        }
        result
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // Also try to restore if terminal output panics while the effect is live.
        let _ = self.restore();
    }
}

fn audition(
    device: &dyn Driver,
    gains: [f64; 10],
    confirm: impl FnOnce(&str) -> Result<bool, String>,
    wait: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let original = device.read(0)?;
    original.restorable()?;
    let requested = curve(gains, &original.hz, original.range)?;
    if requested == original.levels[0] {
        return Err("The driver EQ already has these levels. Nothing changed.".into());
    }
    let preview = format!(
        "{}\nCurrent stereo EQ (both channels)\n{}\nTemporary driver EQ (both channels)\n{}",
        original.range.limits(),
        display(&original.hz, &original.levels[0]),
        display(&original.hz, &requested)
    );
    if !confirm(&preview)? {
        return Ok(false);
    }
    let mut session = Session { device, original, requested, pending: Vec::new() };
    let result = session.apply().and_then(|()| wait());
    session.restore()?;
    result?;
    // Another client could have edited the first channel we restored while
    // we were restoring the other one. Never claim success in that case.
    if device.read(0)? != session.original {
        return Err(CHANGED.into());
    }
    Ok(true)
}

pub(crate) fn status(endpoint_id: &str) -> Result<String, String> {
    let _apartment = super::Apartment::enter()?;
    ks::Control::open(endpoint_id)?.status()
}

pub(crate) fn run(
    endpoint_id: &str,
    gains_db: [f64; 10],
    confirm: impl FnOnce(&str) -> Result<bool, String>,
    wait: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let _route = super::claim_route()?;
    let _apartment = super::Apartment::enter()?;
    audition(&ks::Control::open(endpoint_id)?, gains_db, confirm, wait)
}

#[cfg(test)]
mod tests;
