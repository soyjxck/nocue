// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::collections::VecDeque;

#[derive(Clone, Copy, Default)]
enum Write {
    #[default]
    Apply,
    LostReply,
    Ignored,
    Rejected,
}

type Event = (usize, fn(&mut Fake));

#[derive(Default)]
struct Fake {
    chip: Model,
    cached: Option<Profile>,
    elapsed: Duration,
    writes: Vec<(Duration, u8)>,
    behavior: VecDeque<Write>,
    // Alter the controller after the specified refresh. First refresh is before the first write.
    events: VecDeque<Event>,
    refreshes: usize,
    read_failures: usize,
    speed: Option<Feedback>,
    sensor_error: bool,
}

impl Channel for Fake {
    fn profile(&mut self) -> Result<Profile, Error> {
        if self.read_failures > 0 {
            self.read_failures -= 1;
            return Err(Error::Access);
        }
        Ok(self.cached.unwrap_or(self.chip.0))
    }

    fn feedback(&mut self, zones: u8) -> Result<Feedback, Error> {
        if self.sensor_error {
            Err(Error::Feedback)
        } else if let Some(speed) = self.speed {
            Ok(speed)
        } else {
            self.chip.feedback(zones)
        }
    }

    fn write_low(&mut self, value: u8) -> Result<(), Error> {
        self.writes.push((self.elapsed, value));
        self.cached = Some(Profile { low: value, minimum: value, ..self.chip.0 });
        let write = self.behavior.pop_front().unwrap_or_default();
        if matches!(write, Write::Apply | Write::LostReply) {
            self.chip.write_low(value)?;
        }
        if matches!(write, Write::LostReply | Write::Rejected) { Err(Error::Access) } else { Ok(()) }
    }

    fn wait(&mut self, duration: Duration) {
        self.elapsed += duration;
        if duration > Duration::from_secs(1) {
            self.cached = None;
            self.refreshes += 1;
            if let Some(&(at, event)) = self.events.front()
                && at == self.refreshes
            {
                self.events.pop_front();
                event(self);
            }
        }
    }
}

impl Fake {
    fn event(at: usize, f: fn(&mut Fake)) -> Self {
        Self { events: VecDeque::from([(at, f)]), ..Self::default() }
    }

    fn commands(&self) -> Vec<u8> {
        self.writes.iter().map(|&(_, raw)| raw).collect()
    }
}

#[test]
fn simulation_rounds_up_and_confirms_the_original_automatic_floor() {
    for percent in 0..=u8::MAX {
        if (60..=100).contains(&percent) {
            let report = simulate(percent).unwrap();
            assert_eq!(report.original_raw, 102);
            assert_eq!(report.applied_raw, report.requested_raw);
            assert_eq!(report.restored_raw, report.original_raw);
            let error = i32::from(report.applied_raw) * 100 - i32::from(percent) * 255;
            assert!((0..100).contains(&error));
        } else {
            assert_eq!(simulate(percent), Err(Error::Range));
        }
    }
    assert_eq!(simulate(60).unwrap().applied_raw, 153);
    assert_eq!(simulate(75).unwrap().applied_raw, 192);
    assert_eq!(simulate(100).unwrap().applied_raw, 255);
}

#[test]
fn refuse_out_of_range_requests_before_any_access() {
    for (percent, seconds) in [(59, 15), (101, 1), (60, 0), (100, 301), (100, u16::MAX)] {
        let mut fake = Fake { read_failures: 1, ..Fake::default() };
        assert_eq!(boost(&mut fake, percent, seconds), Err(Error::Range));
        assert_eq!(fake.read_failures, 1);
        assert!(fake.writes.is_empty());
    }
}

#[test]
fn automatic_floor_never_lowers_existing_airflow_or_confuses_live_duty_with_the_minimum() {
    let mut fake = Fake { speed: Some(Feedback { duty: 250, rpm: 3000 }), ..Fake::default() };
    let original = fake.chip.0;
    let result = boost(&mut fake, 75, 5).unwrap();
    assert_eq!(result.output.duty, 250);
    assert_eq!(result.restored, original);
    assert_eq!(result.applied, original.raised(192));
    assert_eq!(fake.writes, [(REFRESH, 192), (REFRESH + Duration::from_secs(5), 102)]);
    assert_eq!(fake.elapsed, REFRESH * 2 + Duration::from_secs(5));

    for existing in [153, 193, 255] {
        let mut fake = Fake::default();
        fake.chip.write_low(existing).unwrap();
        let result = boost(&mut fake, 60, 15).unwrap();
        assert_eq!(result.applied.low, existing);
        assert!(fake.writes.is_empty());
    }
}

#[test]
fn only_complete_stable_automatic_profiles_with_a_running_fan_are_eligible() {
    let good = Model::default().0;
    for original in [
        Profile { mode: 0, ..good },
        Profile { mode: 1, ..good },
        Profile { mode: 3, ..good },
        Profile { zones: 3, ..good },
        Profile { zones: 0, ..good },
        Profile { high: 254, ..good },
        Profile { low: 0, minimum: 0, ..good },
        Profile { minimum: 0, ..good },
        Profile { minimum: 103, ..good },
        Profile { ramp_ms: 5, ..good },
    ] {
        let mut fake = Fake { chip: Model(original), ..Fake::default() };
        assert_eq!(boost(&mut fake, 75, 5), Err(Error::Profile));
        assert!(fake.writes.is_empty());
    }
    for (duty, rpm) in [(101, 1000), (200, 0), (255, 30_001)] {
        let mut fake = Fake { speed: Some(Feedback { duty, rpm }), ..Fake::default() };
        assert_eq!(boost(&mut fake, 75, 5), Err(Error::Feedback));
        assert!(fake.writes.is_empty());
    }
    let mut fake = Fake::event(1, |f| f.chip.0.zones = 7);
    assert_eq!(boost(&mut fake, 75, 5), Err(Error::Changed));
    assert!(fake.writes.is_empty());
}

#[test]
fn a_cached_echo_is_never_proof_and_a_failed_first_write_might_have_reached_the_chip() {
    for (write, error, commands) in [
        (Write::Ignored, Error::Readback, vec![192]),
        (Write::Rejected, Error::Access, vec![192]),
        (Write::LostReply, Error::Access, vec![192, 102]),
    ] {
        let mut fake = Fake { behavior: VecDeque::from([write]), ..Fake::default() };
        assert_eq!(boost(&mut fake, 75, 1), Err(error));
        assert_eq!(fake.commands(), commands);
        assert_eq!(fake.chip.0, Model::default().0);
    }
}

#[test]
fn failed_reads_and_faults_during_a_boost_restore_even_when_fan_telemetry_is_unavailable() {
    let mut missing = Fake::event(2, |f| f.read_failures = 2);
    assert_eq!(boost(&mut missing, 75, 300), Err(Error::Access));
    assert_eq!(missing.commands(), [192, 102]);

    let mut stopped = Fake::event(4, |f| f.speed = Some(Feedback { duty: 255, rpm: 0 }));
    let mut low = Fake::event(2, |f| f.speed = Some(Feedback { duty: 191, rpm: 1500 }));
    let mut hot = Fake::event(3, |f| f.sensor_error = true);
    for fake in [&mut stopped, &mut low, &mut hot] {
        assert_eq!(boost(fake, 75, 300), Err(Error::Feedback));
        assert_eq!(fake.commands(), [192, 102]);
        assert!(fake.elapsed < Duration::from_secs(10));
    }
}

#[test]
fn never_overwrite_a_foreign_floor_a_different_zone_or_a_new_control_mode() {
    let mut higher = Fake::event(2, |f| f.chip.write_low(255).unwrap());
    let mut manual = Fake::event(3, |f| f.chip.0.mode = 1);
    let mut zones = Fake::event(4, |f| f.chip.0.zones = 6);
    for fake in [&mut higher, &mut manual, &mut zones] {
        assert_eq!(boost(fake, 75, 5), Err(Error::Changed));
        assert_eq!(fake.commands(), [192]);
    }
    let mut restored = Fake::event(2, |f| f.chip = Model::default());
    assert_eq!(boost(&mut restored, 75, 5), Err(Error::Readback));
    assert_eq!(restored.commands(), [192]);
}

#[test]
fn restoration_retries_only_while_still_owned_and_never_accepts_cache_or_acknowledgement_alone() {
    for (first, second, success) in
        [(Write::LostReply, Write::Rejected, true), (Write::Rejected, Write::Apply, true), (Write::Ignored, Write::Ignored, false)]
    {
        let mut fake = Fake { behavior: VecDeque::from([Write::Apply, first, second]), ..Fake::default() };
        let result = boost(&mut fake, 100, 1);
        if success {
            assert_eq!(result.unwrap().restored, Model::default().0);
        } else {
            assert_eq!(result, Err(Error::Handback));
            assert_eq!(fake.chip.0.low, 255);
        }
        assert_eq!(fake.writes.len(), if matches!(first, Write::LostReply) { 2 } else { 3 });
    }
    let mut lost = Fake::event(2, |f| f.read_failures = 10);
    assert_eq!(boost(&mut lost, 75, 1), Err(Error::Handback));
    assert_eq!(lost.commands(), [192]);
    assert_eq!(lost.chip.0, Model::default().0.raised(192));
}
