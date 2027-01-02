// SPDX-License-Identifier: GPL-3.0-or-later
use super::{native, record, wddm};
use nocue_core::sensor::{SensorInfo, SensorKind, SensorSource, Values, ids};
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

pub(super) const MAX_CARDS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Metric {
    Temperature,
    Load,
    Power,
    HotSpot,
    Memory,
    Fan,
    Clock,
}

impl Metric {
    const ALL: [Self; 7] = [Self::Temperature, Self::Load, Self::Power, Self::HotSpot, Self::Memory, Self::Fan, Self::Clock];

    pub(super) fn info(self, number: usize) -> SensorInfo {
        let (id, name, kind) = match self {
            Self::Temperature => (ids::GPU_TEMPERATURE, "temperature", SensorKind::Temperature),
            Self::Load => (ids::GPU_LOAD, "load", SensorKind::Load),
            Self::Power => (ids::GPU_POWER, "power", SensorKind::Power),
            Self::HotSpot => (ids::GPU_HOTSPOT, "hot spot", SensorKind::Temperature),
            Self::Memory => (ids::GPU_MEMORY_TEMPERATURE, "memory temperature", SensorKind::Temperature),
            Self::Fan => (ids::GPU_FAN_RPM, "fan speed", SensorKind::Speed),
            Self::Clock => (ids::GPU_CLOCK, "clock", SensorKind::Clock),
        };
        if number == 1 {
            SensorInfo::new(id, format!("GPU {name}"), kind)
        } else {
            SensorInfo::new(id.replacen("gpu.", &format!("gpu.{number}."), 1), format!("GPU {number} {name}"), kind)
        }
    }

    pub(super) fn valid(self, value: f64) -> bool {
        match self {
            Self::Temperature | Self::HotSpot | Self::Memory => (0.0..=150.0).contains(&value),
            Self::Load => (0.0..=100.0).contains(&value),
            Self::Power => (0.0..=3000.0).contains(&value),
            Self::Fan => (0.0..=30_000.0).contains(&value),
            Self::Clock => (0.0..=20_000.0).contains(&value),
        }
    }
}

pub(super) trait Graphics: Send {
    fn init(&mut self) -> bool;
    fn devices(&mut self) -> usize;
    fn supports(&self, device: usize, metric: Metric) -> bool;
    fn refresh(&mut self, _device: usize) {}
    fn read(&mut self, device: usize, metric: Metric) -> Option<f64>;
    fn shutdown(&mut self);
}

struct Card {
    index: usize,
    fields: Vec<(Metric, SensorInfo)>,
}

pub(super) struct Gpu<N: Graphics>(pub(super) N, Vec<Card>);

impl<N: Graphics> Gpu<N> {
    #[cfg(test)]
    pub(super) fn open(library: N) -> Option<Self> {
        Self::indexed(library, 1)
    }

    fn indexed(mut library: N, first: usize) -> Option<Self> {
        if !library.init() {
            return None;
        }
        // Balance successful initialization on every exit, including an empty device list.
        let mut gpu = Self(library, vec![]);
        let count = gpu.0.devices();
        if count > MAX_CARDS {
            return None;
        }
        for index in 0..count {
            let number = first + index;
            let fields: Vec<_> = Metric::ALL
                .into_iter()
                .filter(|&metric| gpu.0.supports(index, metric))
                .map(|metric| (metric, metric.info(number)))
                .collect();
            // A listed card owns its slot even if all of its probes failed this time.
            gpu.1.push(Card { index, fields });
        }
        (!gpu.1.is_empty()).then_some(gpu)
    }
}

impl<N: Graphics> Drop for Gpu<N> {
    fn drop(&mut self) {
        self.0.shutdown();
    }
}

impl<N: Graphics> SensorSource for Gpu<N> {
    fn sensors(&self) -> Vec<SensorInfo> {
        self.1.iter().flat_map(|card| card.fields.iter().map(|(_, info)| info.clone())).collect()
    }

    fn read_into(&mut self, values: &mut Values) {
        for card in &self.1 {
            self.0.refresh(card.index);
            for (metric, info) in &card.fields {
                let sample = self.0.read(card.index, *metric).filter(|&v| metric.valid(v));
                record(values, &info.id, sample);
            }
        }
    }
}

const RETRY: Duration = Duration::from_secs(15);
const EXPIRY: Duration = Duration::from_secs(3);

enum Attempt {
    NotInstalled,
    Late,
    Open { source: Box<dyn SensorSource>, count: usize, partial: bool },
}

struct Vendor {
    id: u32,
    open: Box<dyn FnMut(usize) -> Attempt + Send>,
    source: Option<Box<dyn SensorSource>>,
    count: Option<usize>,
    last_try: Option<Instant>,
    retries: u8,
    partial: bool,
    silent: u8,
    fallback: Option<wddm::Key>,
}

impl Vendor {
    fn new<N: Graphics + 'static>(id: u32, mut load: impl FnMut() -> Option<N> + Send + 'static) -> Self {
        let open = move |first| {
            let Some(library) = load() else { return Attempt::NotInstalled };
            let Some(gpu) = Gpu::indexed(library, first) else { return Attempt::Late };
            let partial = gpu.1.iter().any(|card| !card.fields.iter().any(|(metric, _)| *metric == Metric::Temperature));
            Attempt::Open { count: gpu.1.len(), source: Box::new(gpu), partial }
        };
        Self { id, open: Box::new(open), source: None, count: None, last_try: None, retries: 0, partial: false, silent: 0, fallback: None }
    }

    fn probe(&mut self, first: usize, windows_count: usize, now: Instant) {
        if self.count == Some(0) || (self.source.is_some() && !self.partial) {
            return;
        }
        let delay = if self.retries <= 8 { RETRY } else { Duration::from_secs(300) };
        if self.last_try.is_some_and(|last| now.saturating_duration_since(last) < delay) {
            return;
        }
        self.last_try = Some(now);
        match (self.open)(first) {
            Attempt::NotInstalled if self.count.is_none() && self.retries == 0 => self.count = Some(0),
            Attempt::Open { source, count, partial } if self.count.map_or(count >= windows_count, |known| count == known) => {
                self.source = Some(source);
                self.count = Some(count);
                self.partial = partial;
                self.silent = 0;
                if !partial {
                    self.retries = 0;
                    return;
                }
            }
            _ if self.count.is_none() => {
                // Do not give a later vendor the first slot while the earlier
                // library is starting. A stray DLL alone is not proof of a GPU.
                if windows_count != 0 {
                    self.count = Some(windows_count);
                } else if self.retries >= 8 {
                    self.count = Some(0);
                }
            }
            _ => {}
        }
        self.retries = self.retries.saturating_add(1);
    }

    fn read<F: FnMut() -> wddm::Probes>(&mut self, first: usize, windows: &wddm::Windows<F>, report: &mut Report) -> Option<usize> {
        let unassigned = self.count.is_none();
        self.probe(first, windows.count(self.id), report.at);
        let count = self.count?;
        if unassigned && count == 1 && (self.source.is_none() || self.partial) {
            // During startup only a single matching adapter can safely stand
            // in for the missing vendor temperature. Pin that exact adapter.
            self.fallback = windows.single(self.id);
        }
        let mut info = Vec::new();
        if let Some(source) = &mut self.source {
            source.read_into(&mut report.values);
            info = source.sensors();
        }
        let mut missing = false;
        for number in first..first + count {
            let temperature = Metric::Temperature.info(number);
            missing |= !report.values.contains_key(&temperature.id);
            if !info.iter().any(|sensor| sensor.id == temperature.id) {
                info.push(temperature);
            }
        }
        // Reopen after a sustained loss, even if load or a second board still works.
        if missing && self.source.is_some() && !self.partial {
            self.silent += 1;
            if self.silent == 30 {
                self.partial = true;
                self.last_try = Some(report.at);
            }
        } else {
            self.silent = 0;
        }
        if self.partial && !info.iter().any(|sensor| report.values.contains_key(&sensor.id)) {
            // A reset may need the old context and DLL to close before they can be reopened.
            self.source = None;
        }
        if !missing {
            self.fallback = None;
        } else if let Some(key) = self.fallback {
            record(&mut report.values, &Metric::Temperature.info(first).id, windows.fallback(key));
        }
        report.info.extend(info);
        Some(count)
    }
}

struct Report {
    at: Instant,
    info: Vec<SensorInfo>,
    values: Values,
}

struct Group<F> {
    vendors: [Vendor; 3],
    windows: wddm::Windows<F>,
}

impl<F: FnMut() -> wddm::Probes + Send> Group<F> {
    fn sample(&mut self, now: Instant) -> Report {
        let mut report = Report { at: now, info: Vec::new(), values: Values::new() };
        self.windows.scan(now);
        let mut next = 1;
        let mut covered = [(0, false); 3];
        for (vendor, entry) in self.vendors.iter_mut().zip(&mut covered) {
            let Some(count) = vendor.read(next, &self.windows, &mut report) else {
                return report;
            };
            *entry = (vendor.id, count != 0);
            next += count;
        }
        // Vendor APIs and Windows may enumerate the same boards in different orders.
        self.windows.configure(next, covered);
        self.windows.read_at(&mut report.values, now);
        report.info.extend(self.windows.sensors());
        report
    }
}

pub(super) fn start() -> Option<impl SensorSource> {
    let mut group = Group {
        vendors: [
            Vendor::new(0x10de, native::Nvidia::load),
            Vendor::new(0x1002, native::Radeon::load),
            Vendor::new(0x8086, native::Intel::load),
        ],
        windows: wddm::Windows::new(1, [(0, false); 3], native::adapters),
    };
    Worker::start(move |now| group.sample(now))
}

struct Worker {
    _lifetime: Sender<()>,
    latest: Arc<Mutex<Option<Arc<Report>>>>,
    known: Vec<SensorInfo>,
}

impl Worker {
    fn start(mut sample: impl FnMut(Instant) -> Report + Send + 'static) -> Option<Self> {
        let (lifetime, stop) = mpsc::channel();
        let latest = Arc::new(Mutex::new(None));
        let output = latest.clone();
        thread::Builder::new()
            .name("Graphics sensors".into())
            .spawn(move || {
                loop {
                    // No library call, including initialization or shutdown, runs under the mailbox lock.
                    let at = Instant::now();
                    let report = Arc::new(sample(at));
                    *output.lock().unwrap_or_else(PoisonError::into_inner) = Some(report);
                    if stop.recv_timeout(Duration::from_secs(1)) != Err(RecvTimeoutError::Timeout) {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { _lifetime: lifetime, latest, known: Vec::new() })
    }

    fn read_at(&mut self, values: &mut Values, now: Instant) {
        for info in &self.known {
            values.remove(&info.id);
        }
        let current = self.latest.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let Some(report) = current else { return };
        // Keep known temperature IDs even after a failed reopen or a stalled
        // driver so the combined temperature cannot silently drop a component.
        for sensor in &report.info {
            if !self.known.iter().any(|known| known.id == sensor.id) {
                self.known.push(sensor.clone());
            }
        }
        if now.saturating_duration_since(report.at) < EXPIRY {
            values.extend(report.values.clone());
        }
    }
}

impl SensorSource for Worker {
    fn sensors(&self) -> Vec<SensorInfo> {
        self.known.clone()
    }

    fn read_into(&mut self, values: &mut Values) {
        self.read_at(values, Instant::now());
    }
}

#[cfg(test)]
mod tests;
