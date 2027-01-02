// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::time::Clock;
use nocue_core::{
    limit::Stop,
    option::Options,
    store::{Log, NoLog},
};
use nocue_engine::Effects;
use std::sync::{Mutex, atomic::AtomicUsize};

#[derive(Default)]
struct EmptySockets {
    probes: AtomicUsize,
    stop: Stop,
}

fn found(id: &str) -> Found {
    Found { id: id.into(), name: "Corsair memory".into(), parent: None, is_tested: true }
}

impl Family<dyn LightingDevice> for EmptySockets {
    fn name(&self) -> &str {
        "Memory"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        self.stop.request();
        Ok(vec![found("memory"), found("lamp:serial")])
    }
    fn open(&self, _: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        self.probes.fetch_add(1, SeqCst);
        Ok(None)
    }
}

#[test]
fn a_listed_device_that_never_opens_backs_off_instead_of_reporting_an_unplug() {
    let hub = Hub::new(Clock::manual(), Arc::new(NoLog), Default::default());
    let sockets = Arc::new(EmptySockets::default());
    let mut lamp = Lamp::of(sockets.clone(), found("memory"));
    let run = Run::new();
    let config = LightingConfig { enabled: false, ..Default::default() };
    for _ in 0..60 {
        lamp.tick(&Frame {
            hub: &hub,
            run: &run,
            effects: &Effects,
            config: &config,
            sensors: &SensorSnapshot::default(),
            now: hub.clock.now(),
        });
        assert!(!lamp.is_gone && lamp.report.is_none());
        hub.clock.advance(1000);
    }
    assert_eq!(sockets.probes.load(SeqCst), 6);
    assert!(lock(&hub.lamps).is_empty());
}

#[test]
fn only_a_wired_device_that_was_here_before_is_gone() {
    let mut retry = Retry::default();
    assert!(!unplugged(&mut retry, ms(0), true, true));
    assert!(!retry.ready(ms(2999)));
    assert!(retry.ready(ms(3000)));
    assert!(unplugged(&mut retry, ms(3000), false, true));
}

#[derive(Default)]
struct Secrets(Mutex<Vec<String>>);

impl Log for Secrets {
    fn event(&self, _: &str) {}
    fn problem(&self, _: &str) {}
    fn keep_out(&self, text: &str) {
        lock(&self.0).push(text.into());
    }
    fn recent(&self) -> String {
        String::new()
    }
    fn finish(&self, _: Duration) {}
}

#[test]
fn discovery_hides_the_serial_but_not_the_word_memory() {
    let log = Arc::new(Secrets::default());
    let hub = Arc::new(Hub::new(Clock::manual(), log.clone(), Default::default()));
    let run = Arc::new(Run::new());
    run.cleanup.request();
    let sockets = Arc::new(EmptySockets { stop: run.stop.clone(), ..Default::default() });
    let mut lights = Lights { hub, families: vec![sockets], effects: Arc::new(Effects), threads: BTreeMap::new() };
    lights.work(&run);
    for thread in lights.threads.into_values() {
        thread.join().unwrap();
    }
    assert_eq!(&*lock(&log.0), &["lamp:serial"]);
}
