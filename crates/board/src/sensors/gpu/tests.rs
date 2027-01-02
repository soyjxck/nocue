// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::sensors::tests::{FakeCards, cards};
use nocue_core::sensor::add_chip_max;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn absent() -> Vendor {
    Vendor::new(0x8086, || None::<FakeCards>)
}

fn group(first: Vendor, second: Vendor) -> Group<impl FnMut() -> wddm::Probes> {
    Group { vendors: [first, second, absent()], windows: wddm::Windows::new(1, [(0, false); 3], wddm::Probes::new) }
}

#[test]
fn mixed_vendors_share_one_sequence_and_absent_drivers_are_probed_once() {
    let calls = Arc::new(AtomicUsize::new(0));
    let attempts = calls.clone();
    let mut group = Group {
        vendors: [
            Vendor::new(0x10de, move || {
                attempts.fetch_add(1, Ordering::SeqCst);
                None::<FakeCards>
            }),
            Vendor::new(0x1002, || Some(cards(2))),
            Vendor::new(0x8086, || Some(cards(1))),
        ],
        windows: wddm::Windows::new(1, [(0, false); 3], wddm::Probes::new),
    };
    let start = Instant::now();
    for n in 0..32 {
        let values = group.sample(start + Duration::from_secs(n)).values;
        assert_eq!(values.len(), 20);
        assert!(values.contains_key("gpu.temperature"));
        assert!(values.contains_key("gpu.2.load"));
        assert_eq!(values["gpu.3.power"], 160.5);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[derive(Default)]
struct Driver {
    init_error: bool,
    missing: bool,
    load_only: bool,
    disconnected: Arc<AtomicBool>,
}

impl Graphics for Driver {
    fn init(&mut self) -> bool {
        !self.init_error
    }
    fn devices(&mut self) -> usize {
        2
    }
    fn supports(&self, device: usize, metric: Metric) -> bool {
        if device == 0 && self.missing {
            return false;
        }
        metric == Metric::Load || (metric == Metric::Temperature && (device == 1 || !self.load_only))
    }
    fn read(&mut self, device: usize, metric: Metric) -> Option<f64> {
        if device == 0 && self.disconnected.load(Ordering::SeqCst) {
            return None;
        }
        Some(if metric == Metric::Load {
            50.0
        } else if device == 0 {
            82.0
        } else {
            37.0
        })
    }
    fn shutdown(&mut self) {}
}

#[test]
fn a_late_first_vendor_never_gives_its_numbers_to_integrated_graphics() {
    let mut init_error = true;
    let late = Vendor::new(0x10de, move || {
        let driver = Driver { init_error, ..Default::default() };
        init_error = false;
        Some(driver)
    });
    let mut group = group(late, Vendor::new(0x1002, || Some(cards(1))));
    let now = Instant::now();
    for seconds in [0, 1, 14] {
        let sample = group.sample(now + Duration::from_secs(seconds));
        assert!(!sample.values.contains_key(ids::GPU_TEMPERATURE));
    }
    let sample = group.sample(now + RETRY);
    assert_eq!(sample.values[ids::GPU_TEMPERATURE], 82.0);
    assert_eq!(sample.values["gpu.3.temperature"], 51.0);
}

#[test]
fn a_leftover_library_with_no_windows_card_does_not_permanently_rename_the_only_card() {
    let mut group = group(Vendor::new(0x10de, || Some(cards(0))), Vendor::new(0x1002, || Some(cards(1))));
    let now = Instant::now();
    for round in 0..8 {
        assert!(group.sample(now + RETRY * round).values.is_empty());
    }
    let report = group.sample(now + RETRY * 8);
    assert_eq!(report.values[ids::GPU_TEMPERATURE], 51.0);
    assert!(!report.values.contains_key("gpu.2.temperature"));
}

#[test]
fn a_single_windows_adapter_can_bridge_a_late_driver_without_taking_a_second_number() {
    let mut ready = false;
    let first = Vendor::new(0x10de, move || {
        let count = usize::from(ready);
        ready = true;
        Some(cards(count))
    });
    let mut group = Group {
        vendors: [first, Vendor::new(0x1002, || Some(cards(1))), absent()],
        windows: wddm::Windows::new(1, [(0, false); 3], || {
            let mut probes = wddm::Probes::new();
            probes.insert(wddm::Key::new(0x10de, 42, Some((1, 2, 3)), (0, 1), 0), Box::new(|| Some(720)));
            probes
        }),
    };
    let start = Instant::now();
    let first = group.sample(start);
    assert_eq!(first.values[ids::GPU_TEMPERATURE], 72.0);
    assert_eq!(first.values["gpu.2.temperature"], 51.0);
    let ready = group.sample(start + RETRY);
    assert_eq!(ready.values[ids::GPU_TEMPERATURE], 51.0);
    assert!(ready.values.contains_key(ids::GPU_LOAD));
    assert!(!ready.values.contains_key("gpu.3.temperature"));
}

#[test]
fn a_changed_or_ambiguous_windows_inventory_cannot_supply_the_missing_temperature() {
    let mut scan = 0;
    let mut group = Group {
        vendors: [Vendor::new(0x10de, || Some(cards(0))), absent(), absent()],
        windows: wddm::Windows::new(1, [(0, false); 3], || {
            scan += 1;
            let mut probes = wddm::Probes::new();
            if scan != 3 {
                probes.insert(wddm::Key::new(0x10de, 42, Some((1, 2, 3)), (0, 1), 0), Box::new(|| Some(720)));
            }
            if scan != 1 {
                probes.insert(wddm::Key::new(0x10de, 42, Some((2, 2, 3)), (0, 2), 0), Box::new(|| Some(370)));
            }
            probes
        }),
    };
    let start = Instant::now();
    assert_eq!(group.sample(start).values[ids::GPU_TEMPERATURE], 72.0);
    for seconds in [30, 60] {
        let report = group.sample(start + Duration::from_secs(seconds));
        assert!(report.values.is_empty());
        assert_eq!(report.info, [Metric::Temperature.info(1)]);
    }
}

#[test]
fn a_silent_card_or_temperature_is_reprobed_even_when_other_metrics_work() {
    for load_only in [false, true] {
        let mut initial = true;
        let vendor = Vendor::new(0x1002, move || {
            let driver = Driver { missing: initial && !load_only, load_only: initial && load_only, ..Default::default() };
            initial = false;
            Some(driver)
        });
        let mut group = group(vendor, absent());
        let now = Instant::now();
        let first = group.sample(now);
        assert!(!first.values.contains_key(ids::GPU_TEMPERATURE));
        assert_eq!(first.values.contains_key(ids::GPU_LOAD), load_only);
        assert_eq!(first.values["gpu.2.temperature"], 37.0);
        let next = group.sample(now + RETRY);
        assert_eq!(next.values[ids::GPU_TEMPERATURE], 82.0);
        assert_eq!(next.values["gpu.2.temperature"], 37.0);
    }
}

#[test]
fn combined_temperature_never_recovers_with_only_the_cooler_card_after_a_failed_reopen() {
    let offline = Arc::new(AtomicBool::new(false));
    let disconnected = offline.clone();
    let vendor = Vendor::new(0x10de, move || {
        (!disconnected.load(Ordering::SeqCst)).then(|| Driver { disconnected: disconnected.clone(), ..Default::default() })
    });
    let mut group = group(vendor, absent());
    let now = Instant::now();
    let mut max = |seconds| {
        let mut report = group.sample(now + Duration::from_secs(seconds));
        report.info.push(SensorInfo::new(ids::CPU_TEMPERATURE, "CPU", SensorKind::Temperature));
        report.values.insert(ids::CPU_TEMPERATURE.into(), 51.0);
        add_chip_max(&mut report.info, &mut report.values);
        assert_eq!(report.values["gpu.2.temperature"], 37.0);
        report.values.get(ids::CPU_GPU_TEMPERATURE).copied()
    };
    assert_eq!(max(0), Some(82.0));
    offline.store(true, Ordering::SeqCst);
    for second in 1..=65 {
        assert_eq!(max(second), None);
    }
    offline.store(false, Ordering::SeqCst);
    assert_eq!(max(66), Some(82.0));
}

#[test]
fn a_stuck_graphics_call_cannot_block_reads_or_shutdown_and_stale_reports_expire() {
    let (entered, started) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let mut worker = Worker::start(move |at| {
        entered.send(()).unwrap();
        wait.recv().unwrap();
        done.send(()).unwrap();
        Report { at, info: vec![], values: Values::new() }
    })
    .unwrap();
    let timeout = Duration::from_secs(2);
    started.recv_timeout(timeout).unwrap();
    let at = Instant::now();
    let mut values = Values::from([(ids::CPU_TEMPERATURE.into(), 54.0)]);
    worker.read_at(&mut values, at);
    assert_eq!(values.len(), 1);
    *worker.latest.lock().unwrap() =
        Some(Arc::new(Report { at, info: vec![Metric::Temperature.info(1)], values: Values::from([(ids::GPU_TEMPERATURE.into(), 81.0)]) }));
    worker.read_at(&mut values, at);
    assert_eq!(values[ids::GPU_TEMPERATURE], 81.0);
    worker.read_at(&mut values, at + EXPIRY);
    assert_eq!(values, Values::from([(ids::CPU_TEMPERATURE.into(), 54.0)]));
    assert_eq!(worker.sensors(), [Metric::Temperature.info(1)]);
    drop(worker);
    release.send(()).unwrap();
    finished.recv_timeout(timeout).unwrap();
}
