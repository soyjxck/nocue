// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use nocue_core::screen::ScreenInput;

const LENGTH: Duration = Duration::from_millis(600);
/// One frame of a glide, about as fast as the screen can show them.
pub const STEP: Duration = Duration::from_millis(33);

/// A reading that glides to each new value. Driven only by the time it is given, so the same calls always give the same pictures.
#[derive(Default)]
pub struct Glide(Option<Move>);

struct Move {
    id: String,
    from: f64,
    to: f64,
    start: Duration,
    last: Duration,
}

impl Glide {
    /// Jumps when there is nothing true to glide from: a first reading, another sensor, one that was missing, or a caller whose time
    /// stands still or went back.
    pub fn update(&mut self, id: &str, reading: Option<f64>, now: Duration) -> Option<f64> {
        let Some(to) = reading else {
            self.0 = None;
            return None;
        };
        match &mut self.0 {
            Some(m) if m.id == id && (now > m.last || (now == m.last && to == m.to)) => {
                if to != m.to {
                    (m.from, m.to, m.start) = (m.at(now), to, now);
                }
                m.last = now;
            }
            other => *other = Some(Move { id: id.into(), from: to, to, start: now, last: now }),
        }
        self.at(now)
    }

    pub fn at(&self, now: Duration) -> Option<f64> {
        self.0.as_ref().map(|m| m.at(now))
    }

    fn moves(&self, now: Duration) -> bool {
        self.0.as_ref().is_some_and(|m| m.from != m.to && now.saturating_sub(m.start) < LENGTH)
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
        if self.moves(input.time) {
            let mut ahead = STEP;
            while self.moves(input.time + ahead - STEP) {
                if !looks_the_same(input.time + ahead) {
                    return ahead;
                }
                ahead += STEP;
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
    fn at(&self, now: Duration) -> f64 {
        let left = 1.0 - now.saturating_sub(self.start).div_duration_f64(LENGTH).min(1.0);
        self.to + (self.from - self.to) * left.powi(3)
    }
}
