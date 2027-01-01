// SPDX-License-Identifier: GPL-3.0-or-later
//! Only a fresh report can advance an action. The UI clock can cancel one, never trigger one.
use std::time::Duration;

const HOT: Duration = Duration::from_secs(10);
const COUNTDOWN: Duration = Duration::from_secs(30);
pub(super) const STALE: Duration = Duration::from_secs(3);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Phase {
    #[default]
    Watching,
    Hot(Duration),
    Raising,
    Shown(Duration),
}

#[derive(Default)]
pub(super) struct Gate {
    last: Option<Duration>,
    phase: Phase,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Wait,
    Raise,
    Due,
    Cancel,
}

impl Gate {
    pub(super) fn expires(&self) -> Option<Duration> {
        self.last.map(|last| last.saturating_add(STALE))
    }

    pub(super) fn warning(&self) -> bool {
        matches!(self.phase, Phase::Raising | Phase::Shown(_))
    }

    pub(super) fn shown(&mut self, now: Duration) -> bool {
        if self.phase != Phase::Raising || self.expires().is_none_or(|end| now >= end) {
            return false;
        }
        self.phase = Phase::Shown(now.saturating_add(COUNTDOWN));
        true
    }

    pub(super) fn remaining(&self, now: Duration) -> Option<u64> {
        match self.phase {
            Phase::Shown(end) => Some(end.saturating_sub(now).as_millis().div_ceil(1000).clamp(1, 30) as u64),
            _ => None,
        }
    }

    pub(super) fn sample(&mut self, received: Duration, now: Duration, hot: bool) -> Step {
        if received > now
            || now.saturating_sub(received) >= STALE
            || self.expires().is_some_and(|end| now >= end)
            || self.last.is_some_and(|last| received < last)
        {
            return Step::Cancel;
        }
        self.last = Some(received);
        if !hot {
            if self.warning() {
                return Step::Cancel;
            }
            self.phase = Phase::Watching;
            return Step::Wait;
        }
        match self.phase {
            Phase::Watching => self.phase = Phase::Hot(received),
            Phase::Hot(start) if received.saturating_sub(start) >= HOT => {
                self.phase = Phase::Raising;
                return Step::Raise;
            }
            Phase::Shown(end) if received >= end => return Step::Due,
            _ => {}
        }
        Step::Wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: u64) -> Duration {
        Duration::from_secs(t)
    }

    fn hot(gate: &mut Gate, t: u64) -> Step {
        gate.sample(s(t), s(t), true)
    }

    fn warning() -> Gate {
        let mut gate = Gate::default();
        for t in 0..10 {
            assert_eq!(hot(&mut gate, t), Step::Wait);
        }
        assert_eq!(hot(&mut gate, 10), Step::Raise);
        assert!(gate.shown(s(10)));
        assert_eq!(gate.remaining(s(10)), Some(30));
        assert_eq!(gate.remaining(s(11)), Some(29));
        gate
    }

    #[test]
    fn spikes_do_not_accumulate() {
        let mut gate = Gate::default();
        for t in 0..120 {
            assert_eq!(gate.sample(s(t), s(t), t % 10 != 0), Step::Wait);
        }
    }

    #[test]
    fn a_warning_must_be_shown_for_a_full_thirty_seconds() {
        let mut gate = Gate::default();
        for t in 0..=90 {
            assert_eq!(hot(&mut gate, t), if t == 10 { Step::Raise } else { Step::Wait });
        }
        assert!(gate.shown(s(90)));
        assert!(!gate.shown(s(91)));
        for t in 91..120 {
            assert_eq!(hot(&mut gate, t), Step::Wait);
        }
        assert_eq!(gate.sample(s(119), s(120), true), Step::Wait);
        assert_eq!(hot(&mut gate, 120), Step::Due);
    }

    #[test]
    fn a_fresh_low_sample_even_at_the_deadline_cancels() {
        let mut gate = warning();
        for t in 11..40 {
            assert_eq!(hot(&mut gate, t), Step::Wait);
        }
        assert_eq!(gate.sample(s(40), s(40), false), Step::Cancel);
    }

    #[test]
    fn loss_of_reports_a_long_ui_stall_or_time_reversal_cancels() {
        for (received, now) in [(13, 13), (11, 15), (9, 11), (12, 11), (3600, 3600)] {
            assert_eq!(warning().sample(s(received), s(now), true), Step::Cancel);
        }
        assert_eq!(Gate::default().sample(s(2), s(5), true), Step::Cancel);
    }
}
