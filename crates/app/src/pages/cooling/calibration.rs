// SPDX-License-Identifier: GPL-3.0-or-later
//! Passive calibration. Only a new service report can count as a sample.
//! Nothing in this module can change a fan rule or request a speed.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use nocue_core::{
    config::channel_key,
    device::ChannelKind,
    ipc::ServiceEvent,
    state::{AlertLevel, ChannelState, CoolingStatus, SystemState},
};
use nocue_window::FanResponse;

use crate::logic::{
    advice::{self, Mood},
    hardware,
    session::Session,
    units,
};

const GAP: Duration = Duration::from_secs(5);
const KEEP: Duration = Duration::from_secs(30 * 60);
const SETTLE: Duration = Duration::from_secs(3);
const MIN_READINGS: usize = 5;
const MAX_FANS: usize = 128;

/// At most nine readings for each of the 100 possible running duties.
/// Bins stay separate so a stable 35% never gets averaged with 39%.
#[derive(Default)]
struct Fan {
    port: u8,
    steady: Option<(u8, Duration)>,
    levels: BTreeMap<u8, VecDeque<(Duration, u16)>>,
}

impl Fan {
    fn observe(&mut self, channel: &ChannelState, now: Duration) {
        if self.port != channel.index {
            *self = Self { port: channel.index, ..Self::default() };
        }
        self.levels.retain(|_, samples| {
            while samples.front().is_some_and(|(at, _)| now.saturating_sub(*at) >= KEEP) {
                samples.pop_front();
            }
            !samples.is_empty()
        });
        let Some((duty, rpm)) = reading(channel) else {
            self.steady = None;
            return;
        };
        let Some((_, from)) = self.steady.filter(|(old, _)| *old == duty) else {
            self.steady = Some((duty, now));
            return;
        };
        if now.saturating_sub(from) < SETTLE {
            return;
        }
        let samples = self.levels.entry(duty).or_default();
        if samples.back().is_some_and(|(at, _)| now.saturating_sub(*at) < Duration::from_secs(1)) {
            return;
        }
        if samples.len() >= 9 {
            samples.pop_front();
        }
        samples.push_back((now, rpm));
    }

    fn curve(&self) -> Vec<Point> {
        self.levels
            .iter()
            .filter_map(|(&duty, samples)| {
                if samples.len() < MIN_READINGS {
                    return None;
                }
                let mut rpms: Vec<_> = samples.iter().map(|(_, rpm)| *rpm).collect();
                rpms.sort_unstable();
                let rpm = *rpms.get(rpms.len() / 2)?;
                // Reject variable speeds. One spurious tachometer reading can be ignored.
                let outliers = rpms.iter().filter(|r| r.abs_diff(rpm) > rpm / 10).count();
                (outliers <= 1 && rpms.len() - outliers >= MIN_READINGS).then_some(Point { duty, rpm })
            })
            .collect()
    }
}

/// A target can arrive before the controller has acted on it. It never substitutes for a measurement.
fn reading(channel: &ChannelState) -> Option<(u8, u16)> {
    let duty = channel.duty.filter(|d| (1..=100).contains(d))?;
    if channel.target.is_some_and(|target| !(1..=100).contains(&target) || duty.abs_diff(target) > 2) {
        return None;
    }
    Some((duty, channel.rpm.filter(|rpm| *rpm > 0)?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Point {
    duty: u8,
    rpm: u16,
}

impl Point {
    fn label(self) -> String {
        format!("{}% · {}", self.duty, units::speed(self.rpm))
    }
}

/// Interpolate locally between two measured points. Never predict a stall threshold or an unobserved maximum.
fn estimate(points: &[Point], duty: u8) -> Option<u16> {
    let right = points.partition_point(|p| p.duty < duty);
    let high = points.get(right)?;
    if high.duty == duty {
        return Some(high.rpm);
    }
    let low = points.get(right.checked_sub(1)?)?;
    let gap = high.duty.checked_sub(low.duty)?;
    if gap == 0 || gap > 15 || high.rpm < low.rpm {
        return None;
    }
    let step = u32::from(high.rpm - low.rpm) * u32::from(duty.checked_sub(low.duty)?);
    let increase = (step + u32::from(gap / 2)) / u32::from(gap);
    low.rpm.checked_add(u16::try_from(increase).ok()?)
}

#[derive(Default)]
pub struct Calibration {
    last: Option<Duration>,
    fans: BTreeMap<String, Fan>,
}

fn normal(state: &SystemState) -> bool {
    state.cooling == CoolingStatus::Normal
        && !state.alerts.iter().any(|a| a.level >= AlertLevel::Warning)
        && !state.channels.iter().any(|c| c.kind == ChannelKind::Pump && c.rpm == Some(0))
}

impl Calibration {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn hear(&mut self, event: &ServiceEvent, now: Duration) {
        let state = match event {
            ServiceEvent::State(state) if normal(state) => state,
            ServiceEvent::Key(_) | ServiceEvent::Config(_) => return,
            _ => return self.clear(),
        };
        if self.last.is_some_and(|last| now < last || now.saturating_sub(last) >= GAP) {
            self.clear();
        }
        self.last = Some(now);
        // Rebuild membership on each report. Forget unplugged fans immediately, even if their port is reused later.
        let mut previous = std::mem::take(&mut self.fans);
        for channel in state.channels.iter().filter(|c| c.kind == ChannelKind::Fan).take(MAX_FANS) {
            let id = channel_key(&channel.device_id, &channel.key);
            let mut fan = previous.remove(&id).unwrap_or_default();
            fan.observe(channel, now);
            self.fans.insert(id, fan);
        }
    }

    /// Only followers of the displayed rule participate. Group membership and custom names can change mid-session.
    pub(super) fn describe(
        &self,
        session: &Session,
        followers: &[&ChannelState],
        selected: Option<u8>,
        limit: f64,
    ) -> (String, Vec<FanResponse>) {
        let mut rows = Vec::new();
        let note = advice_for(session.state(), session.coolant(), limit, session.fahrenheit());
        let paused = note.is_some() || !session.can_change() || self.last.is_none();
        let names = session.names();
        let many = session.hardware().is_some_and(|h| hardware::only_controller(h).is_none());
        let mut qualified = 0;
        let mut measured = 0;
        let mut below = false;
        let mut flat = false;
        let mut stuck = false;
        let mut missing = 0;
        for channel in followers.iter().copied().filter(|c| c.kind == ChannelKind::Fan).take(MAX_FANS) {
            let id = channel_key(&channel.device_id, &channel.key);
            let group = session.groups().iter().find(|g| g.fans.contains(&id));
            let mut name = names.channel(&channel.device_id, &channel.key);
            if let Some(group) = group {
                name.push_str(&format!(" · {}", group.name));
            }
            if many {
                name.push_str(&format!(" · {}", names.device(&channel.device_id)));
            }
            let mut row = FanResponse {
                name: name.into(),
                id: id.clone().into(),
                can_measure: !paused && reading(channel).is_some(),
                ..Default::default()
            };
            let points = self.fans.get(&id).map(Fan::curve).unwrap_or_default();
            row.measured = if paused {
                "Paused".into()
            } else if hardware::is_stuck(channel) {
                stuck = true;
                "0 RPM with power requested".into()
            } else if channel.duty.is_none() || channel.rpm.is_none() {
                missing += 1;
                "Waiting for measured duty and RPM".into()
            } else if reading(channel).is_none() {
                "Waiting for a steady speed".into()
            } else if let (Some(first), Some(last)) = (points.first(), points.last()) {
                measured += 1;
                if let Some(percent) = selected {
                    below |= percent < first.duty;
                    row.estimate = match estimate(&points, percent) {
                        Some(rpm) => format!("{percent}% ≈ {}", units::speed(rpm)).into(),
                        None => format!("{percent}% · no estimate").into(),
                    };
                }
                if first == last {
                    first.label().into()
                } else {
                    qualified += 1;
                    flat |= last.duty - first.duty >= 15 && last.rpm <= first.rpm.saturating_add(first.rpm / 20);
                    format!("{}  →  {}", first.label(), last.label()).into()
                }
            } else {
                "Learning from steady speeds".into()
            };
            rows.push(row);
        }
        let tip = note.unwrap_or_else(|| {
            if paused {
                "Waiting for fresh readings.".into()
            } else if stuck {
                "A fan reports 0 RPM under power. Check its connection before tuning.".into()
            } else if below {
                "This speed is below the observed range for at least one fan. Check that every fan turns.".into()
            } else if flat {
                "RPM barely rises as duty increases. Check the fan connections and control mode.".into()
            } else if missing == rows.len() {
                "Calibration needs measured duty and RPM. Some controllers only report targets.".into()
            } else if measured == 0 {
                "Learning automatically. Each speed needs five steady readings after the fan settles.".into()
            } else if qualified == 0 {
                "So far each measured fan has held one speed. Let normal use reveal other speeds.".into()
            } else if rows.len() == 1 {
                "Measured at several speeds. Compare the RPM before tuning.".into()
            } else {
                format!("{} of {} fans measured at multiple speeds. Compare the readings before tuning.", qualified, rows.len())
            }
        });
        (tip, rows)
    }
}

fn advice_for(state: Option<&SystemState>, coolant: Option<f64>, limit: f64, fahrenheit: bool) -> Option<String> {
    let Some(state) = state else { return Some("Waiting for a fresh cooling report.".into()) };
    if !normal(state) {
        return Some("Calibration paused. Check Home for cooling status and alerts.".into());
    }
    let coolant = coolant.filter(|value| value.is_finite())?;
    if advice::closeness(coolant, limit) == Mood::Good {
        return None;
    }
    let margin = advice::spare(coolant, limit, fahrenheit);
    Some(format!("Coolant {}. {margin}. Check airflow before tuning.", units::temperature(coolant, fahrenheit, 1)))
}

#[cfg(test)]
mod tests;
