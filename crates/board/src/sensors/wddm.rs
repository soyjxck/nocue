// SPDX-License-Identifier: GPL-3.0-or-later
//! Temperatures from Windows display drivers when a vendor API is unavailable.
use super::{
    gpu::{MAX_CARDS, Metric},
    record,
};
use nocue_core::sensor::{SensorInfo, SensorSource, Values};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Key {
    pub vendor: u32,
    pub luid: (i32, u32),
    pub physical: u32,
}

pub(super) type Probes = BTreeMap<Key, Box<dyn Fn() -> Option<u32> + Send>>;

pub(super) struct Windows<F> {
    first: usize,
    covered: [(u32, bool); 3],
    enumerate: F,
    scanned: Option<Instant>,
    probes: Probes,
    slots: BTreeMap<Key, SensorInfo>,
}

impl<F: FnMut() -> Probes> Windows<F> {
    pub(super) fn new(first: usize, covered: [(u32, bool); 3], enumerate: F) -> Self {
        Self { first, covered, enumerate, scanned: None, probes: Probes::new(), slots: BTreeMap::new() }
    }

    fn read_at(&mut self, values: &mut Values, now: Instant) {
        if self.scanned.is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(30)) {
            self.probes = (self.enumerate)();
            self.probes.retain(|key, _| !self.covered.contains(&(key.vendor, true)));
            self.scanned = Some(now);
        }
        // A removed board leaves a hole. Reordering adapters must never redirect a saved curve to its neighbour.
        for info in self.slots.values() {
            values.remove(&info.id);
        }
        for (&key, probe) in &self.probes {
            let Some(raw @ 1..=1500) = probe() else { continue };
            let count = self.slots.len();
            if count == MAX_CARDS && !self.slots.contains_key(&key) {
                continue;
            }
            let info = self.slots.entry(key).or_insert_with(|| Metric::Temperature.info(self.first + count));
            record(values, &info.id, Some(f64::from(raw) / 10.0));
        }
    }
}

impl<F: FnMut() -> Probes + Send> SensorSource for Windows<F> {
    fn sensors(&self) -> Vec<SensorInfo> {
        self.probes.keys().filter_map(|key| self.slots.get(key).cloned()).collect()
    }

    fn read_into(&mut self, values: &mut Values) {
        self.read_at(values, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocue_core::sensor::ids;

    fn probe(probes: &mut Probes, luid: u32, physical: u32, raw: Option<u32>) {
        probes.insert(Key { vendor: 0x8086, luid: (0, luid), physical }, Box::new(move || raw));
    }

    #[test]
    fn linked_adapters_have_distinct_ids_and_a_missing_gpu_does_not_renumber_another() {
        let mut scan = 0;
        let mut win = Windows::new(1, [(0, false); 3], || {
            scan += 1;
            let mut probes = Probes::new();
            if scan != 2 {
                probe(&mut probes, 7, 0, Some(578));
            }
            probe(&mut probes, 7, 1, Some(455));
            if scan >= 2 {
                probe(&mut probes, 5, 0, Some(600));
            }
            probes
        });
        let start = Instant::now();
        let mut values = Values::new();
        win.read_at(&mut values, start);
        assert_eq!(values[ids::GPU_TEMPERATURE], 57.8);
        assert_eq!(values["gpu.2.temperature"], 45.5);
        assert_eq!(win.sensors().len(), 2);
        win.read_at(&mut values, start + Duration::from_secs(30));
        assert!(!values.contains_key(ids::GPU_TEMPERATURE));
        assert!(win.sensors().iter().all(|s| s.id != ids::GPU_TEMPERATURE));
        assert_eq!(values["gpu.2.temperature"], 45.5);
        assert_eq!(values["gpu.3.temperature"], 60.0);
        win.read_at(&mut values, start + Duration::from_secs(60));
        assert_eq!(values[ids::GPU_TEMPERATURE], 57.8);
        assert_eq!(values["gpu.3.temperature"], 60.0);
    }

    #[test]
    fn failed_samples_are_removed_immediately_and_recover_in_the_same_slot() {
        use std::sync::{
            Arc,
            atomic::{AtomicU32, Ordering},
        };
        let raw = Arc::new(AtomicU32::new(562));
        let mut win = Windows::new(1, [(0, false); 3], || {
            let mut probes = Probes::new();
            let raw = raw.clone();
            probes.insert(
                Key { vendor: 0x8086, luid: (0, 1), physical: 0 },
                Box::new(move || {
                    let sample = raw.load(Ordering::Relaxed);
                    (sample != 0).then_some(sample)
                }),
            );
            probes
        });
        let mut values = Values::new();
        win.read_into(&mut values);
        assert_eq!(values[ids::GPU_TEMPERATURE], 56.2);
        raw.store(0, Ordering::Relaxed);
        win.read_into(&mut values);
        assert!(values.is_empty());
        raw.store(589, Ordering::Relaxed);
        win.read_into(&mut values);
        assert_eq!(values[ids::GPU_TEMPERATURE], 58.9);
    }

    #[test]
    fn vendor_readings_survive_and_unavailable_or_implausible_readings_are_omitted() {
        let mut win = Windows::new(2, [(0x10de, true), (0x1002, false), (0x8086, false)], || {
            let mut probes = Probes::new();
            let nvidia = Key { vendor: 0x10de, luid: (0, 1), physical: 0 };
            probes.insert(nvidia, Box::new(|| panic!("already covered by NVML")));
            for (index, raw) in [None, Some(0), Some(1501), Some(u32::MAX), Some(630)].into_iter().enumerate() {
                probe(&mut probes, 9, index as u32, raw);
            }
            probes
        });
        let mut values = Values::from([(ids::GPU_TEMPERATURE.into(), 54.0)]);
        win.read_into(&mut values);
        assert_eq!(values[ids::GPU_TEMPERATURE], 54.0);
        assert_eq!(values["gpu.2.temperature"], 63.0);
        assert_eq!(values.len(), 2);
        assert_eq!(win.sensors().len(), 1);
    }
}
