// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::{Duration, Instant};

use nocue_core::sensor::{SensorInfo, SensorKind, SensorSource, Values, ids};

use crate::pawn::{self, Clock, Processor};

mod dimms;
mod external;
mod fans;
mod formats;
mod gpu;
mod storage;
mod wddm;
#[cfg(test)]
use gpu::{Gpu, Graphics, Metric};

#[allow(unsafe_code)]
mod native;

/// Probe optional libraries once. Keep separate providers so a driver reset affects only its own readings.
pub fn sensor_sources() -> Vec<Box<dyn SensorSource>> {
    let mut providers: Vec<Box<dyn SensorSource>> =
        vec![Box::new(Load { times: pawn::cpu_times, memory: pawn::memory_load, previous: None })];
    if let Some(clock) = Clock::new() {
        providers.push(Box::new(clock));
    }
    if pawn::sensor_access() {
        providers.push(Box::new(Retry::new(Processor::open)));
        if let Some(source) = dimms::Dimms::open() {
            providers.push(Box::new(source));
        }
    }
    let after_nvidia = gpu::register(&mut providers, 1, native::Nvidia::load);
    let after_amd = gpu::register(&mut providers, after_nvidia, native::Radeon::load);
    let next = gpu::register(&mut providers, after_amd, native::Intel::load);
    // Vendor APIs and Windows may enumerate the same boards in different orders.
    // Append only vendors with no native provider, keeping all existing IDs.
    let covered = [(0x10de, after_nvidia > 1), (0x1002, after_amd > after_nvidia), (0x8086, next > after_amd)];
    providers.push(Box::new(wddm::Windows::new(next, covered, native::adapters)));
    if let Some(drives) = storage::Drives::start() {
        providers.push(Box::new(drives));
    }
    if let Some(headers) = fans::Headers::start() {
        providers.push(Box::new(headers));
    }
    providers.push(Box::new(external::Feed::default()));
    providers
}

fn record(values: &mut Values, id: &str, sample: Option<f64>) {
    if let Some(number) = sample.filter(|n| n.is_finite()) {
        values.insert(id.to_owned(), number);
    } else {
        values.remove(id);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CpuTimes {
    pub(crate) idle: u64,
    pub(crate) kernel: u64,
    pub(crate) user: u64,
}

impl CpuTimes {
    fn load_since(self, before: Self) -> Option<f64> {
        // GetSystemTimes includes idle in kernel time.
        let kernel = self.kernel.checked_sub(before.kernel)?;
        let user = self.user.checked_sub(before.user)?;
        let total = kernel.checked_add(user)?;
        let busy = total.checked_sub(self.idle.checked_sub(before.idle)?)?;
        (total > 0).then(|| 100.0 * busy as f64 / total as f64)
    }
}

struct Load<T, M> {
    times: T,
    memory: M,
    previous: Option<CpuTimes>,
}

impl<T: FnMut() -> Option<CpuTimes> + Send, M: FnMut() -> Option<u32> + Send> SensorSource for Load<T, M> {
    fn sensors(&self) -> Vec<SensorInfo> {
        vec![
            SensorInfo::new(ids::CPU_LOAD, "CPU load", SensorKind::Load),
            SensorInfo::new(ids::MEMORY_LOAD, "Memory load", SensorKind::Load),
        ]
    }

    fn read_into(&mut self, values: &mut Values) {
        let now = (self.times)();
        let cpu = now.zip(self.previous).and_then(|(end, start)| end.load_since(start));
        self.previous = now;
        record(values, ids::CPU_LOAD, cpu);
        record(values, ids::MEMORY_LOAD, (self.memory)().filter(|&p| p <= 100).map(f64::from));
    }
}

impl SensorSource for Clock {
    fn sensors(&self) -> Vec<SensorInfo> {
        vec![SensorInfo::new(ids::CPU_CLOCK, "CPU clock (Windows average)", SensorKind::Clock)]
    }

    fn read_into(&mut self, values: &mut Values) {
        record(values, ids::CPU_CLOCK, self.mhz());
    }
}

impl SensorSource for Processor {
    fn sensors(&self) -> Vec<SensorInfo> {
        let name = if self.is_amd() { "CPU temperature (Tctl)" } else { "CPU package" };
        let mut info = vec![SensorInfo::new(ids::CPU_TEMPERATURE, name, SensorKind::Temperature)];
        if self.measures_power() {
            info.push(SensorInfo::new(ids::CPU_POWER, "CPU package power", SensorKind::Power));
        }
        info
    }

    fn read_into(&mut self, values: &mut Values) {
        record(values, ids::CPU_TEMPERATURE, self.temperature());
        record(values, ids::CPU_POWER, self.watts(Instant::now()));
    }
}

struct Retry<S, F> {
    open: F,
    source: Option<S>,
    info: Vec<SensorInfo>,
    last_try: Instant,
    silent: u8,
}

impl<S: SensorSource, F: FnMut() -> Option<S>> Retry<S, F> {
    fn new(mut open: F) -> Self {
        Self::with_source(open(), open)
    }

    fn with_source(source: Option<S>, open: F) -> Self {
        // These providers enumerate their fixed set of sensors when the driver is opened.
        let info = source.as_ref().map_or_else(Vec::new, SensorSource::sensors);
        Self { source, info, last_try: Instant::now(), open, silent: 0 }
    }

    fn read_at(&mut self, values: &mut Values, now: Instant) {
        if self.source.is_none() && now.saturating_duration_since(self.last_try) >= Duration::from_secs(15) {
            self.last_try = now;
            self.source = (self.open)();
            self.info = self.source.as_ref().map_or_else(Vec::new, SensorSource::sensors);
        }
        let Some(source) = self.source.as_mut() else { return };
        source.read_into(values);
        if self.info.iter().any(|info| values.contains_key(&info.id)) {
            self.silent = 0;
        } else {
            self.silent += 1;
            if self.silent == 30 {
                self.source = None;
                self.info.clear();
                self.last_try = now;
                self.silent = 0;
            }
        }
    }
}

impl<S: SensorSource, F: FnMut() -> Option<S> + Send> SensorSource for Retry<S, F> {
    fn sensors(&self) -> Vec<SensorInfo> {
        self.info.clone()
    }

    fn read_into(&mut self, values: &mut Values) {
        self.read_at(values, Instant::now());
    }
}

#[cfg(test)]
mod tests;
