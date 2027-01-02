// SPDX-License-Identifier: GPL-3.0-or-later
//! The last five minutes of every sensor. Kept while the window is closed, so that the lines are already there when it opens.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use nocue_core::sensor::{Values, ids};

use super::hardware;

pub const SECONDS: usize = 300;
/// What the home page shows. These have a line whatever else there is.
const FIRST: [&str; 3] = [ids::COOLANT, ids::CPU_TEMPERATURE, ids::GPU_TEMPERATURE];
/// The names come from another program, and memory is set aside for each: 300 KB for this many.
const MOST_LINES: usize = 128;

#[derive(Default)]
pub struct History {
    /// By sensor: one value a second, oldest first. `None` where there was no reading.
    lines: BTreeMap<String, VecDeque<Option<f32>>>,
    seconds: usize,
    last: Option<u64>,
}

impl History {
    pub fn add(&mut self, now: Duration, values: &Values) {
        let second = now.as_secs();
        // Two reports can fall into one second. The later one wins.
        let step = self.last.map_or(1, |last| second.saturating_sub(last)).min(SECONDS as u64) as usize;
        self.last = Some(second);
        self.seconds = (self.seconds + step).min(SECONDS);
        // The coolant of every cooler comes early too, because any of them may be the one that matters.
        let is_first = |id: &&str| FIRST.contains(id) || hardware::is_coolant(id);
        let ids = || values.keys().map(String::as_str);
        for id in ids().filter(is_first).chain(ids().filter(|id| !is_first(id))) {
            if !self.lines.contains_key(id) && self.lines.len() < MOST_LINES {
                self.lines.insert(id.into(), VecDeque::new());
            }
        }
        for (id, line) in &mut self.lines {
            let reading = values.get(id).map(|v| *v as f32);
            // A report just over a second later can cross two clock boundaries.
            // Bridge only between actual readings, never before a sensor first appears.
            let fill = if step == 2 && line.back().is_some_and(Option::is_some) { reading } else { None };
            line.extend(std::iter::repeat_n(fill, step));
            // One that is new has been silent until now.
            while line.len() < self.seconds {
                line.push_front(None);
            }
            while line.len() > SECONDS {
                line.pop_front();
            }
            if let Some(newest) = line.back_mut() {
                *newest = reading;
            }
        }
    }

    /// Empty for a sensor that never had a reading.
    pub fn line(&self, id: &str) -> Vec<Option<f32>> {
        self.lines.get(id).map(|line| line.iter().copied().collect()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coolant(value: f64) -> Values {
        [(ids::COOLANT.to_string(), value)].into()
    }

    #[test]
    fn keeps_five_minutes_and_shows_gaps() {
        let mut history = History::default();
        history.add(Duration::from_secs(100), &coolant(30.0));
        history.add(Duration::from_secs(103), &coolant(31.0));
        history.add(Duration::from_millis(103_900), &coolant(31.5));
        assert_eq!(history.line(ids::COOLANT), [Some(30.0), None, None, Some(31.5)]);
        assert!(history.line(ids::CPU_TEMPERATURE).is_empty());
        history.add(Duration::from_secs(20_000), &coolant(32.0));
        let line = history.line(ids::COOLANT);
        assert_eq!((line.len(), line.iter().flatten().count()), (SECONDS, 1));
        assert!(history.line("other").is_empty());
    }

    #[test]
    fn small_delays_do_not_break_a_continuous_line() {
        let mut history = History::default();
        for tick in 0..600 {
            history.add(Duration::from_millis(tick * 1010), &coolant(31.0));
        }
        assert_eq!(history.line(ids::COOLANT), vec![Some(31.0); SECONDS]);
        history.add(Duration::from_millis(607_000), &[("new".into(), 42.0)].into());
        assert_eq!(history.line("new").iter().flatten().count(), 1);
        assert_eq!(history.line(ids::COOLANT).last(), Some(&None));
    }

    #[test]
    fn every_cooler_has_a_line_and_all_are_equally_long() {
        let mut history = History::default();
        history.add(Duration::from_secs(1), &coolant(30.0));
        history.add(Duration::from_secs(2), &[("a/coolant".to_string(), 33.0), ("a/fan1".into(), 900.0)].into());
        assert_eq!((history.line("a/coolant"), history.line(ids::COOLANT)), (vec![None, Some(33.0)], vec![Some(30.0), None]));
        assert_eq!(history.line("a/fan1"), [None, Some(900.0)]);
        for second in 3..=1000 {
            history.add(Duration::from_secs(second), &[(format!("{second}/coolant"), 30.0)].into());
        }
        assert!(history.lines.len() == MOST_LINES && history.lines.values().all(|line| line.len() == SECONDS));
    }

    #[test]
    fn what_matters_has_a_line_however_much_there_is() {
        let mut values: Values = (0..500).map(|i| (format!("a/{i}"), 1.0)).collect();
        values.extend([(ids::CPU_TEMPERATURE.to_string(), 50.0), ("z/coolant".into(), 30.0)]);
        let mut history = History::default();
        history.add(Duration::from_secs(1), &values);
        assert_eq!((history.line(ids::CPU_TEMPERATURE), history.line("z/coolant")), (vec![Some(50.0)], vec![Some(30.0)]));
        assert_eq!(history.lines.len(), MOST_LINES);
    }
}
