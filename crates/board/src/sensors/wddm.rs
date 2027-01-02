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
pub(super) enum Location {
    Pci(u32, u32, u32),
    Luid(i32, u32),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Key {
    pub vendor: u32,
    pub device: u32,
    pub location: Location,
    pub physical: u32,
}

impl Key {
    pub(super) fn new(vendor: u32, device: u32, pci: Option<(u32, u32, u32)>, luid: (i32, u32), physical: u32) -> Self {
        // A LUID belongs to this instance of the driver. Prefer the physical address across a reset.
        let location = match pci {
            Some((bus @ 0..=255, slot @ 0..=31, function @ 0..=7)) => Location::Pci(bus, slot, function),
            _ => Location::Luid(luid.0, luid.1),
        };
        Self { vendor, device, location, physical }
    }
}

pub(super) type Probes = BTreeMap<Key, Box<dyn Fn() -> Option<u32> + Send>>;

fn temperature(raw: Option<u32>) -> Option<f64> {
    raw.filter(|raw| (1..=1500).contains(raw)).map(|raw| f64::from(raw) / 10.0)
}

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

    pub(super) fn scan(&mut self, now: Instant) {
        if self.scanned.is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(30)) {
            self.probes = (self.enumerate)();
            self.scanned = Some(now);
        }
    }

    pub(super) fn count(&self, vendor: u32) -> usize {
        self.probes.keys().filter(|key| key.vendor == vendor).count()
    }

    pub(super) fn single(&self, vendor: u32) -> Option<Key> {
        let mut matches = self.probes.keys().filter(|key| key.vendor == vendor);
        let key = *matches.next()?;
        matches.next().is_none().then_some(key)
    }

    pub(super) fn fallback(&self, key: Key) -> Option<f64> {
        if self.single(key.vendor)? != key {
            return None;
        }
        temperature(self.probes.get(&key)?())
    }

    pub(super) fn configure(&mut self, first: usize, covered: [(u32, bool); 3]) {
        self.first = first;
        self.covered = covered;
    }

    pub(super) fn read_at(&mut self, values: &mut Values, now: Instant) {
        self.scan(now);
        // A removed board leaves a hole. Reordering adapters must never redirect a saved curve to its neighbour.
        for info in self.slots.values() {
            values.remove(&info.id);
        }
        for (&key, probe) in &self.probes {
            if self.covered.contains(&(key.vendor, true)) {
                continue;
            }
            let Some(celsius) = temperature(probe()) else { continue };
            let count = self.slots.len();
            if count == MAX_CARDS && !self.slots.contains_key(&key) {
                continue;
            }
            let info = self.slots.entry(key).or_insert_with(|| Metric::Temperature.info(self.first + count));
            record(values, &info.id, Some(celsius));
        }
    }
}

impl<F: FnMut() -> Probes + Send> SensorSource for Windows<F> {
    fn sensors(&self) -> Vec<SensorInfo> {
        self.slots.values().cloned().collect()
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
        probes.insert(Key::new(0x8086, 1, None, (0, luid), physical), Box::new(move || raw));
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
        assert!(win.sensors().iter().any(|s| s.id == ids::GPU_TEMPERATURE));
        assert_eq!(values["gpu.2.temperature"], 45.5);
        assert_eq!(values["gpu.3.temperature"], 60.0);
        win.read_at(&mut values, start + Duration::from_secs(60));
        assert_eq!(values[ids::GPU_TEMPERATURE], 57.8);
        assert_eq!(values["gpu.3.temperature"], 60.0);
    }

    #[test]
    fn a_driver_reset_changes_the_luid_but_not_a_pci_adapters_temperature_id() {
        let mut generation = 0;
        let mut win = Windows::new(1, [(0, false); 3], || {
            generation += 1;
            let mut probes = Probes::new();
            let key = Key::new(0x8086, 0x1234, Some((5, 4, 1)), (0, generation), 0);
            let value = 510 + generation;
            probes.insert(key, Box::new(move || Some(value)));
            probes
        });
        let start = Instant::now();
        let mut values = Values::new();
        for i in 0..4 {
            win.read_at(&mut values, start + Duration::from_secs(30 * i));
            assert_eq!(win.sensors().len(), 1);
            assert_eq!(values[ids::GPU_TEMPERATURE], (511 + i) as f64 / 10.0);
        }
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
                Key::new(0x8086, 1, None, (0, 1), 0),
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
            let nvidia = Key::new(0x10de, 1, None, (0, 1), 0);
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
