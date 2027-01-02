// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use nocue_core::screen::ScreenInput;

/// Preview frames and the first look at a new reading.
pub const STEP: Duration = Duration::from_millis(33);
const DEVICE_STEP: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub enum Pace {
    Preview,
    Device,
}

impl Pace {
    fn length(self) -> Duration {
        match self {
            Self::Preview => Duration::from_millis(600),
            Self::Device => DEVICE_STEP * 3,
        }
    }

    fn step(self) -> Duration {
        match self {
            Self::Preview => STEP,
            Self::Device => DEVICE_STEP,
        }
    }
}

/// A reading that glides to each new value. Driven only by the time it is given, so the same calls always give the same pictures.
#[derive(Default)]
pub struct Glide(Option<Move>);

struct Move {
    id: String,
    pace: Pace,
    from: f64,
    to: f64,
    start: Duration,
    last: Duration,
}

impl Glide {
    /// Jumps when there is nothing true to glide from: a first reading, another sensor, one that was missing, or a caller whose time
    /// stands still or went back.
    pub fn update(&mut self, id: &str, reading: Option<f64>, now: Duration, pace: Pace) -> Option<f64> {
        let Some(to) = reading else {
            self.0 = None;
            return None;
        };
        match &mut self.0 {
            Some(m) if m.id == id && (now > m.last || (now == m.last && to == m.to)) => {
                if to != m.to {
                    (m.from, m.to, m.start, m.pace) = (m.at(now), to, now, pace);
                }
                m.last = now;
            }
            other => *other = Some(Move { id: id.into(), pace, from: to, to, start: now, last: now }),
        }
        self.at(now)
    }

    pub fn at(&self, now: Duration) -> Option<f64> {
        self.0.as_ref().map(|m| m.at(now))
    }

    /// False when there is news that has not been drawn yet.
    fn knows(&self, id: &str, reading: Option<f64>) -> bool {
        match (&self.0, reading) {
            (None, None) => true,
            (Some(m), Some(value)) => m.id == id && m.to == value,
            _ => false,
        }
    }

    /// How soon the reading looks different. Many steps of a small move do not: `looks_the_same` compares a moment with now.
    pub fn next_change(&self, id: &str, input: &ScreenInput<'_>, looks_the_same: impl Fn(Duration) -> bool) -> Duration {
        if !self.knows(id, input.sensors.get(id).filter(|value| value.is_finite())) {
            return STEP;
        }
        if let Some(m) = &self.0
            && m.from != m.to
        {
            let mut elapsed = m.elapsed(input.time);
            while elapsed < m.pace.length() {
                elapsed = (elapsed + m.pace.step()).min(m.pace.length());
                let at = m.start.saturating_add(elapsed);
                if !looks_the_same(at) {
                    return at.saturating_sub(input.time);
                }
            }
        }
        // Readings come once a second. Look just after the next one, and again soon if it is late.
        const SECOND: Duration = Duration::from_secs(1);
        match input.time.checked_sub(input.sensors.at) {
            Some(age) if age < SECOND => SECOND - age + Duration::from_millis(20),
            Some(age) if age < 5 * SECOND => SECOND / 10,
            _ => SECOND,
        }
    }
}

impl Move {
    // A film or clock may wake the renderer between steps. Keep the same reading until the next step is due.
    fn elapsed(&self, now: Duration) -> Duration {
        let elapsed = now.saturating_sub(self.start).min(self.pace.length());
        match self.pace {
            Pace::Preview => elapsed,
            Pace::Device => DEVICE_STEP * (elapsed.as_nanos() / DEVICE_STEP.as_nanos()) as u32,
        }
    }

    fn at(&self, now: Duration) -> f64 {
        let left = 1.0 - self.elapsed(now).div_duration_f64(self.pace.length());
        self.to + (self.from - self.to) * left.powi(3)
    }
}
