// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::pawn::package_temperature;

#[test]
fn package_temperature_requires_the_valid_bit_and_a_sensible_target() {
    assert_eq!(package_temperature(0x80250000, 0x00640000), Some(63.0));
    assert_eq!(package_temperature(0x80000000, 0x06640000), Some(100.0));
    assert_eq!(package_temperature(0xF0A5FFFF, 0xFF64ABCD), Some(63.0));
    assert_eq!(package_temperature(0x00250000, 0x00640000), None);
    assert_eq!(package_temperature(0x80250000, 0), None);
    assert_eq!(package_temperature(0x807F0000, 0x00640000), None);
    assert_eq!(package_temperature(u64::MAX, u64::MAX), None);
}

use crate::pawn::tests::Fake;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn intel_reads_two_single_cells_and_omits_stale_or_failed_samples() {
    let fake = Fake::default();
    fake.state().package = Some(0x80250000);
    fake.state().target = Some(0x00640000);
    let mut cpu = fake.intel(true, true).unwrap();
    let mut values = Values::from([(ids::MEMORY_LOAD.into(), 40.0)]);
    cpu.read_into(&mut values);
    assert_eq!(values[ids::CPU_TEMPERATURE], 63.0);
    assert_eq!(fake.state().registers, [0x606, 0x1B1, 0x1A2]);
    fake.state().reply_size = Some(0);
    cpu.read_into(&mut values);
    assert!(!values.contains_key(ids::CPU_TEMPERATURE));
    fake.state().reply_size = None;
    fake.state().target = None;
    cpu.read_into(&mut values);
    assert_eq!(values, Values::from([(ids::MEMORY_LOAD.into(), 40.0)]));
    drop(cpu);
    assert_eq!(fake.state().file_drops, 1);
}

fn load(samples: &[Option<(u64, u64, u64)>], memory: Option<u32>) -> impl SensorSource {
    let mut samples = samples.iter().copied();
    Load {
        times: move || samples.next().flatten().map(|(idle, kernel, user)| CpuTimes { idle, kernel, user }),
        memory: move || memory,
        previous: None,
    }
}

#[test]
fn absent_pawnio_and_nvml_leave_independent_windows_sensors() {
    let fake = Fake::default();
    let mut cpu = Retry::new(|| fake.intel(false, true));
    let mut gpu = Retry::new(|| None::<Gpu<FakeNvml>>);
    assert!(cpu.sensors().is_empty() && gpu.sensors().is_empty());
    let mut windows = load(&[Some((100, 200, 300)), Some((160, 280, 320)), None, Some((200, 300, 350)), Some((200, 300, 350))], Some(68));
    let mut values = Values::from([(ids::COOLANT.into(), 33.0)]);
    assert!(windows.sensors().iter().map(|s| s.id.as_str()).eq([ids::CPU_LOAD, ids::MEMORY_LOAD]));
    for expected in [None, Some(40.0), None, None, None] {
        windows.read_into(&mut values);
        cpu.read_into(&mut values);
        gpu.read_into(&mut values);
        assert_eq!(values.get(ids::CPU_LOAD).copied(), expected);
        assert_eq!(values[ids::MEMORY_LOAD], 68.0);
        assert_eq!(values[ids::COOLANT], 33.0);
    }
    assert_eq!(fake.state().opens, 0);
}

#[test]
fn provider_startup_errors_are_isolated_and_invalid_load_samples_omitted() {
    let fake = Fake::default();
    fake.state().load_error = Some(1117);
    let mut cpu = Retry::new(|| fake.intel(true, true));
    let mut gpu = Retry::new(|| {
        let mut library = FakeNvml::new();
        library.init_error = true;
        Gpu::open(library)
    });
    let mut windows =
        load(&[Some((100, 300, 100)), Some((100, 300, 120)), Some((120, 320, 120)), Some((110, 300, 100)), Some((200, 301, 101))], None);
    let mut values = Values::new();
    for expected in [None, Some(100.0), Some(0.0), None, None] {
        windows.read_into(&mut values);
        cpu.read_into(&mut values);
        gpu.read_into(&mut values);
        assert_eq!(values.get(ids::CPU_LOAD).copied(), expected);
        assert_eq!(values.len(), usize::from(expected.is_some()));
    }
}

#[test]
fn overflowed_cpu_time_and_out_of_range_memory_load_are_absent() {
    let mut windows = load(&[Some((0, 0, 0)), Some((0, u64::MAX, u64::MAX))], Some(101));
    let mut values = Values::new();
    windows.read_into(&mut values);
    windows.read_into(&mut values);
    assert!(values.is_empty());
}

#[derive(Default)]
struct Counts {
    opens: AtomicUsize,
    shutdowns: AtomicUsize,
    frees: AtomicUsize,
}

struct FakeNvml {
    counts: Arc<Counts>,
    init_error: bool,
    missing_device: bool,
    power_export: bool,
    temperature: Option<u32>,
    utilization: Option<u32>,
    power: Option<u32>,
}

impl FakeNvml {
    fn new() -> Self {
        Self {
            counts: Arc::default(),
            init_error: false,
            missing_device: false,
            power_export: true,
            temperature: Some(59),
            utilization: Some(72),
            power: Some(240125),
        }
    }
}

impl Graphics for FakeNvml {
    fn init(&mut self) -> bool {
        !self.init_error
    }

    fn devices(&mut self) -> usize {
        usize::from(!self.missing_device)
    }

    fn supports(&self, _device: usize, metric: Metric) -> bool {
        matches!(metric, Metric::Temperature | Metric::Load) || (metric == Metric::Power && self.power_export)
    }

    fn read(&mut self, _device: usize, metric: Metric) -> Option<f64> {
        match metric {
            Metric::Temperature => self.temperature.map(f64::from),
            Metric::Load => self.utilization.map(f64::from),
            Metric::Power if self.power_export => self.power.map(|mw| f64::from(mw) / 1000.0),
            _ => None,
        }
    }

    fn shutdown(&mut self) {
        self.counts.shutdowns.fetch_add(1, Ordering::SeqCst);
    }
}

impl Drop for FakeNvml {
    fn drop(&mut self) {
        self.counts.frees.fetch_add(1, Ordering::SeqCst);
    }
}

fn check_gpu_without_cpu(installed: bool, admin: bool) {
    let fake = Fake::default();
    let cpu = Retry::new(|| fake.intel(installed, admin));
    assert!(cpu.sensors().is_empty());
    let mut gpu = Gpu::open(FakeNvml::new()).unwrap();
    let counts = gpu.0.counts.clone();
    let mut values = Values::new();
    gpu.read_into(&mut values);
    assert_eq!(values[ids::GPU_TEMPERATURE], 59.0);
    assert_eq!(values[ids::GPU_LOAD], 72.0);
    assert_eq!(values[ids::GPU_POWER], 240.125);
    gpu.0.temperature = None;
    gpu.0.utilization = Some(0);
    gpu.0.power = None;
    gpu.read_into(&mut values);
    assert_eq!(values, Values::from([(ids::GPU_LOAD.into(), 0.0)]));
    gpu.0.temperature = Some(59);
    gpu.0.utilization = Some(101);
    gpu.0.power = Some(240125);
    gpu.read_into(&mut values);
    assert!(!values.contains_key(ids::GPU_LOAD));
    assert_eq!(values[ids::GPU_TEMPERATURE], 59.0);
    assert_eq!(values[ids::GPU_POWER], 240.125);
    drop(gpu);
    assert_eq!(counts.shutdowns.load(Ordering::SeqCst), 1);
    assert_eq!(counts.frees.load(Ordering::SeqCst), 1);
}

#[test]
fn nvml_works_without_pawnio_and_measures_watts() {
    check_gpu_without_cpu(false, true);
}

#[test]
fn nvml_works_without_elevation_and_measures_watts() {
    check_gpu_without_cpu(true, false);
}

#[test]
fn nvml_init_failure_frees_without_shutdown() {
    let mut library = FakeNvml::new();
    let counts = library.counts.clone();
    library.init_error = true;
    assert!(Gpu::open(library).is_none());
    assert_eq!(counts.shutdowns.load(Ordering::SeqCst), 0);
    assert_eq!(counts.frees.load(Ordering::SeqCst), 1);
}

#[test]
fn missing_gpu_after_init_shuts_down_and_frees() {
    let mut library = FakeNvml::new();
    let counts = library.counts.clone();
    library.missing_device = true;
    assert!(Gpu::open(library).is_none());
    assert_eq!(counts.shutdowns.load(Ordering::SeqCst), 1);
    assert_eq!(counts.frees.load(Ordering::SeqCst), 1);
}

#[test]
fn missing_optional_export_removes_only_that_sensor() {
    let mut library = FakeNvml::new();
    library.power_export = false;
    let gpu = Gpu::open(library).unwrap();
    assert!(gpu.sensors().iter().map(|s| s.id.as_str()).eq([ids::GPU_TEMPERATURE, ids::GPU_LOAD]));
}

#[test]
fn late_and_restarted_nvml_reopens_after_15_seconds_and_30_silent_samples() {
    let counts = Arc::<Counts>::default();
    let mut gpu = Retry::new(|| {
        if counts.opens.fetch_add(1, Ordering::SeqCst) == 0 {
            return None;
        }
        let mut library = FakeNvml::new();
        library.counts = counts.clone();
        Gpu::open(library)
    });
    let start = gpu.last_try;
    let mut values = Values::new();
    for s in 0..15 {
        gpu.read_at(&mut values, start + Duration::from_secs(s));
        assert!(values.is_empty() && gpu.sensors().is_empty());
    }
    assert_eq!(counts.opens.load(Ordering::SeqCst), 1);
    gpu.read_at(&mut values, start + Duration::from_secs(15));
    assert_eq!(values[ids::GPU_TEMPERATURE], 59.0);
    assert_eq!(gpu.sensors().len(), 3);
    let stale = &mut gpu.source.as_mut().unwrap().0;
    stale.temperature = None;
    stale.utilization = Some(101);
    stale.power = None;
    for s in 16..=45 {
        gpu.read_at(&mut values, start + Duration::from_secs(s));
        assert!(values.is_empty());
        assert_eq!(gpu.sensors().is_empty(), s == 45);
    }
    assert_eq!(counts.frees.load(Ordering::SeqCst), 1);
    gpu.read_at(&mut values, start + Duration::from_secs(59));
    assert!(values.is_empty());
    gpu.read_at(&mut values, start + Duration::from_secs(60));
    assert_eq!(values[ids::GPU_TEMPERATURE], 59.0);
    assert_eq!(counts.opens.load(Ordering::SeqCst), 3);
    drop(gpu);
    assert_eq!(counts.frees.load(Ordering::SeqCst), 2);
    assert_eq!(counts.shutdowns.load(Ordering::SeqCst), 2);
}

#[test]
fn late_and_restarted_pawnio_follows_the_same_retry_policy() {
    let fake = Fake::default();
    fake.state().load_error = Some(50);
    let mut cpu = Retry::new(|| fake.intel(true, true));
    let start = cpu.last_try;
    let mut values = Values::new();
    fake.state().load_error = None;
    fake.state().package = Some(0x80250000);
    fake.state().target = Some(0x00640000);
    cpu.read_at(&mut values, start + Duration::from_secs(14));
    assert!(values.is_empty());
    cpu.read_at(&mut values, start + Duration::from_secs(15));
    assert_eq!(values[ids::CPU_TEMPERATURE], 63.0);
    fake.state().target = None;
    for s in 16..=45 {
        cpu.read_at(&mut values, start + Duration::from_secs(s));
        assert!(values.is_empty());
    }
    assert!(cpu.sensors().is_empty());
    assert_eq!(fake.state().file_drops, 2);
    fake.state().target = Some(0x00640000);
    cpu.read_at(&mut values, start + Duration::from_secs(60));
    assert_eq!(values[ids::CPU_TEMPERATURE], 63.0);
    assert_eq!(fake.state().opens, 3);
}

struct FakeCards {
    count: usize,
    broken: Option<usize>,
    polls: Vec<usize>,
}

impl Graphics for FakeCards {
    fn init(&mut self) -> bool {
        true
    }
    fn devices(&mut self) -> usize {
        self.count
    }
    fn supports(&self, device: usize, metric: Metric) -> bool {
        device != 1 || metric != Metric::HotSpot
    }
    fn refresh(&mut self, device: usize) {
        self.polls.push(device);
    }
    fn read(&mut self, device: usize, metric: Metric) -> Option<f64> {
        if self.broken == Some(device) {
            return None;
        }
        let base = match metric {
            Metric::Temperature => 51.0,
            Metric::Memory => 62.0,
            Metric::HotSpot => 74.0,
            Metric::Power => 160.5,
            Metric::Load => 35.0,
            Metric::Clock => 1850.0,
            Metric::Fan => 1200.0,
        };
        Some(base + device as f64)
    }
    fn shutdown(&mut self) {}
}

fn cards(count: usize) -> FakeCards {
    FakeCards { count, broken: None, polls: Vec::new() }
}

#[test]
fn graphics_cards_have_separate_readings_and_fail_independently() {
    let mut gpu = Gpu::open(cards(2)).unwrap();
    let mut values = Values::new();
    gpu.read_into(&mut values);
    assert_eq!(values.len(), 13);
    assert_eq!(values[ids::GPU_TEMPERATURE], 51.0);
    assert_eq!(values[ids::GPU_LOAD], 35.0);
    assert_eq!(values[ids::GPU_POWER], 160.5);
    assert_eq!(values["gpu.hotspot"], 74.0);
    assert_eq!(values["gpu.memory.temperature"], 62.0);
    assert_eq!(values["gpu.fan.rpm"], 1200.0);
    assert_eq!(values["gpu.clock"], 1850.0);
    assert_eq!(values["gpu.2.temperature"], 52.0);
    assert_eq!(values["gpu.2.fan.rpm"], 1201.0);
    assert!(!values.contains_key("gpu.2.hotspot"));
    gpu.0.broken = Some(0);
    gpu.read_into(&mut values);
    assert_eq!(values.len(), 6);
    assert!(values.keys().all(|id| id.starts_with("gpu.2.")));
    assert_eq!(gpu.0.polls, [0, 1, 0, 1]);
}

#[test]
fn mixed_vendors_share_one_sequence_and_absent_drivers_are_probed_once() {
    let mut sources = Vec::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let attempts = calls.clone();
    let first = gpu::register(&mut sources, 1, move || {
        attempts.fetch_add(1, Ordering::SeqCst);
        None::<FakeCards>
    });
    let second = gpu::register(&mut sources, first, || Some(cards(2)));
    let third = gpu::register(&mut sources, second, || Some(cards(1)));
    assert_eq!((first, second, third), (1, 3, 4));
    for _ in 0..32 {
        let mut values = Values::new();
        for source in &mut sources {
            source.read_into(&mut values);
        }
        assert_eq!(values.len(), 20);
        assert!(values.contains_key("gpu.temperature"));
        assert!(values.contains_key("gpu.2.load"));
        assert_eq!(values["gpu.3.power"], 160.5);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(Gpu::open(cards(usize::MAX)).is_none());
    assert!(Gpu::open(cards(0)).is_none());
}
