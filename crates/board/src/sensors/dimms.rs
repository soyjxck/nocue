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

pub(super) struct Dimms {
    generation: Generation,
    bus: Option<Bus>,
    slots: Vec<Slot>,
    last_read: Option<Instant>,
}

impl Dimms {
    pub(super) fn open() -> Option<Self> {
        let generation = inventory().generation?;
        let bus = Bus::open(&Limit::time_only(Duration::from_millis(200))).ok()??;
        Some(Self::new(generation, bus))
    }

    fn new(generation: Generation, bus: Bus) -> Self {
        Self { generation, bus: Some(bus), slots: vec![], last_read: None }
    }

    fn refresh(&mut self) {
        let Some(bus) = &mut self.bus else { return };
        let limit = Limit::time_only(Duration::from_millis(100));
        if self.slots.is_empty() {
            match bus.thermometers(self.generation, &limit) {
                Ok(found) if !found.is_empty() => {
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
                // A busy bus gives no answer about whether the machine has sensors.
                Err(e) if e.fault == Fault::Timeout => return,
                _ => {
                    self.bus = None;
                    return;
                }
            }
        }
        for slot in &mut self.slots {
            slot.value = bus.temperature(slot.sensor, &limit);
        }
    }

    fn read_at(&mut self, values: &mut Values, now: Instant) {
        if self.bus.is_some() && self.last_read.is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(5)) {
            self.refresh();
            self.last_read = Some(now);
        }
        // A reading is current until its five-second sampling interval is up.
        // A missed sample immediately invalidates it, including when the bus is busy.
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

    #[test]
    fn ddr5_word_reads_only_with_five_seconds_between_samples() {
        let fake = Fake::default();
        fake.state().thermal.extend([
            ((0x51, 0), 0x1851),
            ((0x51, 0x1A), 0),
            ((0x51, 0x31), 0x02B4),
            ((0x52, 0), 0x0851),
            ((0x53, 0), 0x1851),
            ((0x53, 0x1A), 0),
            ((0x53, 0x31), 0x01FC),
        ]);
        let mut source = Dimms::new(Generation::Ddr5, fake.bus());
        let start = Instant::now();
        let mut values = Values::new();
        for i in 0..5 {
            source.read_at(&mut values, at(start, i));
            assert_eq!(values["memory.1.temperature"], 43.25);
            assert_eq!(values["memory.2.temperature"], 31.75);
            let state = fake.state();
            assert_eq!(state.calls.len(), 12);
            assert_eq!(state.last_wait, Some(0));
            assert!(state.calls.iter().all(|c| c.read && c.data == [0; 40]));
            assert!(state.calls.iter().skip(8).map(|c| (c.address, c.register, c.protocol)).eq([
                (0x51, 0x1A, 2),
                (0x51, 0x31, 3),
                (0x53, 0x1A, 2),
                (0x53, 0x31, 3)
            ]));
        }
        fake.state().busy = true;
        source.read_at(&mut values, at(start, 5));
        assert!(values.is_empty());
        assert_eq!(fake.state().calls.len(), 12);
        fake.state().busy = false;
        fake.state().thermal.insert((0x51, 0x1A), 1); // disabled
        source.read_at(&mut values, at(start, 9));
        assert!(values.is_empty());
        source.read_at(&mut values, at(start, 10));
        assert_eq!(values.len(), 1);
        assert_eq!(fake.state().calls.len(), 15);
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
        let mut source = Dimms::new(Generation::Ddr4, fake.bus());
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
        let mut source = Dimms::new(Generation::Ddr5, fake.bus());
        let start = Instant::now();
        for i in 0..60 {
            source.read_at(&mut Values::new(), at(start, i));
        }
        assert!(source.sensors().is_empty());
        assert_eq!(fake.state().calls.len(), 8);
        assert_eq!(fake.state().file_drops, 1);
    }
}
