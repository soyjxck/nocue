// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::{Duration, Instant};

use nocue_core::{
    device::Fault,
    limit::Limit,
    sensor::{SensorInfo, SensorKind, SensorSource, Values},
};

use super::record;
use crate::{
    inventory::{Generation, inventory},
    pawn::bus::{Bus, Thermometer},
};

struct Slot {
    sensor: Thermometer,
    info: SensorInfo,
    value: Option<f64>,
}

const SAMPLE: Duration = Duration::from_secs(5);
const REOPEN: Duration = Duration::from_secs(15);

pub(super) struct Dimms {
    generation: Generation,
    open_bus: Option<Box<dyn FnMut() -> Option<Bus> + Send>>,
    bus: Option<Bus>,
    slots: Vec<Slot>,
    last_read: Option<(Instant, Duration)>,
    failed: u8,
    scanned: bool,
}

impl Dimms {
    pub(super) fn open() -> Option<Self> {
        Some(Self::new(inventory().generation?, || Bus::open(&Limit::time_only(Duration::from_millis(200))).ok().flatten()))
    }

    fn new(generation: Generation, open: impl FnMut() -> Option<Bus> + Send + 'static) -> Self {
        Self { generation, open_bus: Some(Box::new(open)), bus: None, slots: vec![], last_read: None, failed: 0, scanned: false }
    }

    fn refresh(&mut self) -> Duration {
        if self.bus.is_none() {
            self.bus = self.open_bus.as_mut().and_then(|open| open());
        }
        let Some(bus) = &mut self.bus else { return REOPEN };
        let limit = Limit::time_only(Duration::from_millis(100));
        if !self.scanned {
            match bus.thermometers(self.generation, &limit) {
                Ok(None) if self.slots.is_empty() => {
                    self.bus = None;
                    self.open_bus = None;
                    return REOPEN;
                }
                Ok(Some(found)) if found.is_empty() => {
                    // A device answered, but no supported ID was readable. Check
                    // infrequently in case the driver is still coming up.
                    self.bus = None;
                    return Duration::from_secs(60);
                }
                Ok(Some(found)) if self.slots.is_empty() => {
                    for sensor in found {
                        let index = self.slots.len() + 1;
                        self.slots.push(Slot {
                            sensor,
                            info: SensorInfo::new(
                                nocue_core::sensor::ids::memory_temperature(index),
                                format!("DIMM {index} temperature"),
                                SensorKind::Temperature,
                            ),
                            value: None,
                        });
                    }
                }
                // A replacement handle must identify the same physical sockets before sampling.
                Ok(Some(found)) if found.iter().copied().eq(self.slots.iter().map(|slot| slot.sensor)) => {}
                Err(e) if e.fault == Fault::Timeout => return Duration::ZERO,
                _ => return self.failed_pass(),
            }
            self.scanned = true;
        }
        let mut busy = false;
        let mut answered = false;
        for slot in &mut self.slots {
            slot.value = match bus.temperature(slot.sensor, &limit) {
                Ok(sample) => {
                    answered = true;
                    sample
                }
                Err(error) => {
                    busy |= error.fault == Fault::Timeout;
                    None
                }
            };
        }
        if answered {
            self.failed = 0;
        }
        if busy {
            Duration::ZERO
        } else if answered {
            SAMPLE
        } else {
            self.failed_pass()
        }
    }

    fn failed_pass(&mut self) -> Duration {
        self.failed += 1;
        if self.failed < 3 {
            return SAMPLE;
        }
        self.failed = 0;
        self.bus = None;
        self.scanned = false;
        REOPEN
    }

    fn read_at(&mut self, values: &mut Values, now: Instant) {
        if self.open_bus.is_some() && self.last_read.is_none_or(|(last, delay)| now.saturating_duration_since(last) >= delay) {
            let delay = self.refresh();
            self.last_read = Some((now, delay));
        }
        for slot in &self.slots {
            record(values, &slot.info.id, slot.value);
        }
    }
}

impl SensorSource for Dimms {
    fn sensors(&self) -> Vec<SensorInfo> {
        self.slots.iter().map(|slot| slot.info.clone()).collect()
    }

    fn read_into(&mut self, values: &mut Values) {
        self.read_at(values, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pawn::tests::Fake;

    fn at(t: Instant, seconds: u64) -> Instant {
        t + Duration::from_secs(seconds)
    }

    fn source(generation: Generation, fake: &Fake) -> Dimms {
        let shared = fake.clone();
        Dimms::new(generation, move || Some(shared.bus()))
    }

    #[test]
    fn ddr5_word_reads_only_with_five_seconds_between_samples() {
        let fake = Fake::default();
        fake.state().busy_for_ms = 4; // Simulate a lighting block finishing during the mutex wait.
        fake.state().thermal.extend([
            ((0x51, 0), 0x1851),
            ((0x51, 0x1A), 0),
            ((0x51, 0x31), 0x02B4),
            ((0x52, 0), 0x0851),
            ((0x53, 0), 0x1851),
            ((0x53, 0x1A), 0),
            ((0x53, 0x31), 0x01FC),
        ]);
        let mut source = source(Generation::Ddr5, &fake);
        let start = Instant::now();
        let mut values = Values::new();
        for i in 0..5 {
            source.read_at(&mut values, at(start, i));
            assert_eq!(values["memory.1.temperature"], 43.25);
            assert_eq!(values["memory.2.temperature"], 31.75);
            let state = fake.state();
            assert_eq!(state.calls.len(), 18); // Eight ID reads, six confirmations, two pairs of samples.
            assert_eq!(state.last_wait, Some(20));
            assert!(state.calls.iter().all(|c| c.read && c.data == [0; 40]));
            assert!(state.calls.iter().skip(14).map(|c| (c.address, c.register, c.protocol)).eq([
                (0x51, 0x1A, 2),
                (0x51, 0x31, 3),
                (0x53, 0x1A, 2),
                (0x53, 0x31, 3)
            ]));
        }
        fake.state().busy_for_ms = 25;
        source.read_at(&mut values, at(start, 5));
        assert!(values.is_empty());
        assert_eq!(fake.state().calls.len(), 18);
        fake.state().busy_for_ms = 4;
        fake.state().thermal.insert((0x51, 0x1A), 1); // disabled
        source.read_at(&mut values, at(start, 6));
        assert_eq!(values["memory.2.temperature"], 31.75);
        source.read_at(&mut values, at(start, 10));
        assert_eq!(values.len(), 1);
        assert_eq!(fake.state().calls.len(), 21);
        fake.state().reply_size = Some(2);
        source.read_at(&mut values, at(start, 15));
        assert!(values.is_empty());
    }

    #[test]
    fn ddr4_big_endian_id_alarm_bits_and_sensor_shutdown() {
        let fake = Fake::default();
        fake.state().thermal.extend([
            ((0x18, 7), 0x0188), // foreign
            ((0x19, 7), 0x0122),
            ((0x19, 1), 0),
            ((0x19, 5), 0x48E2),
            ((0x1A, 7), 0x0022),
            ((0x1A, 1), 0),
            ((0x1A, 5), 0xF81F),
        ]);
        let mut source = source(Generation::Ddr4, &fake);
        let start = Instant::now();
        let mut values = Values::new();
        fake.state().busy = true;
        source.read_at(&mut values, start);
        assert!(fake.state().calls.is_empty());
        fake.state().busy = false;
        source.read_at(&mut values, at(start, 5));
        assert_eq!(values["memory.1.temperature"], 36.5);
        assert_eq!(values["memory.2.temperature"], -0.5);
        assert!(fake.state().calls.iter().all(|c| c.read && c.protocol == 3 && matches!(c.register, 7 | 1 | 5)));
        fake.state().thermal.insert((0x19, 1), 1);
        fake.state().thermal.remove(&(0x1A, 5));
        source.read_at(&mut values, at(start, 10));
        assert!(values.is_empty());
    }

    #[test]
    fn no_thermal_devices_cost_one_scan_only() {
        let fake = Fake::default();
        let mut source = source(Generation::Ddr5, &fake);
        let start = Instant::now();
        for i in 0..60 {
            source.read_at(&mut Values::new(), at(start, i));
        }
        assert!(source.sensors().is_empty());
        assert_eq!(fake.state().calls.len(), 8);
        assert_eq!(fake.state().file_drops, 1);
    }

    #[test]
    fn an_unrecognized_reply_is_not_proof_of_an_empty_bus() {
        let fake = Fake::default();
        fake.state().thermal.insert((0x51, 0), 0xffff);
        let mut source = source(Generation::Ddr5, &fake);
        let start = Instant::now();
        let mut values = Values::new();
        source.read_at(&mut values, start);
        assert!(values.is_empty());
        fake.state().thermal.extend([((0x51, 0), 0x1851), ((0x51, 0x1a), 0), ((0x51, 0x31), 0x0400)]);
        source.read_at(&mut values, at(start, 60));
        assert_eq!(values["memory.1.temperature"], 64.0);
    }

    #[test]
    fn incomplete_identification_does_not_give_the_second_dimm_the_first_name() {
        for (code, errors) in [(1117, 1), (1117, 3), (433, 1)] {
            let fake = Fake::default();
            fake.state().thermal.extend([
                ((0x51, 0), 0x1851),
                ((0x51, 0x1A), 0),
                ((0x51, 0x31), 0x0400),
                ((0x53, 0), 0x1851),
                ((0x53, 0x1A), 0),
                ((0x53, 0x31), 0x0200),
            ]);
            let mut left = errors;
            fake.state().before = Some(Box::new(move |call| {
                if call.address == 0x51 && call.register == 0 && left > 0 {
                    left -= 1;
                    return Err(std::io::Error::from_raw_os_error(code));
                }
                Ok(())
            }));
            let mut source = source(Generation::Ddr5, &fake);
            let mut values = Values::new();
            let now = Instant::now();
            source.read_at(&mut values, now);
            if errors == 3 {
                assert!(source.sensors().is_empty() && values.is_empty());
                source.read_at(&mut values, at(now, 5));
            }
            assert_eq!(values["memory.1.temperature"], 64.0);
            assert_eq!(values["memory.2.temperature"], 32.0);
        }
    }

    #[test]
    fn late_driver_and_dead_handle_recover_without_restarting_the_source() {
        let fake = Fake::default();
        fake.state().thermal.extend([((0x51, 0), 0x1851), ((0x51, 0x1A), 0), ((0x51, 0x31), 0x0400)]);
        let shared = fake.clone();
        let mut ready = false;
        let mut source = Dimms::new(Generation::Ddr5, move || {
            if !ready {
                ready = true;
                return None;
            }
            Some(shared.bus())
        });
        let now = Instant::now();
        let mut values = Values::new();
        for seconds in [0, 14] {
            source.read_at(&mut values, at(now, seconds));
            assert!(values.is_empty());
        }
        source.read_at(&mut values, at(now, 15));
        assert_eq!(values["memory.1.temperature"], 64.0);
        fake.state().reply_size = Some(2);
        for seconds in [20, 25, 30] {
            source.read_at(&mut values, at(now, seconds));
            assert!(values.is_empty());
        }
        assert_eq!(fake.state().file_drops, 1);
        fake.state().reply_size = None;
        source.read_at(&mut values, at(now, 45));
        assert_eq!(values["memory.1.temperature"], 64.0);
        assert_eq!(fake.state().opens, 2);
    }
}
