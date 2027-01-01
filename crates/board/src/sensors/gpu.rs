// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Retry, record};
use nocue_core::sensor::{SensorInfo, SensorKind, SensorSource, Values, ids};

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
        Self::indexed(library, 1, MAX_CARDS)
    }

    fn indexed(mut library: N, first: usize, capacity: usize) -> Option<Self> {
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
            if gpu.1.len() == capacity {
                break;
            }
            let number = first + gpu.1.len();
            let fields: Vec<_> = Metric::ALL
                .into_iter()
                .filter(|&metric| gpu.0.supports(index, metric))
                .map(|metric| (metric, metric.info(number)))
                .collect();
            if !fields.is_empty() {
                gpu.1.push(Card { index, fields });
            }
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

pub(super) fn register<N: Graphics + 'static>(
    providers: &mut Vec<Box<dyn SensorSource>>,
    first: usize,
    load: impl Fn() -> Option<N> + Send + 'static,
) -> usize {
    // Keep the original IDs for the first GPU across vendors. Reserve a fixed
    // range per library so that a restarted provider cannot replace a neighbour.
    let Some(gpu) = load().and_then(|lib| Gpu::indexed(lib, first, MAX_CARDS)) else { return first };
    let count = gpu.1.len();
    providers.push(Box::new(Retry::with_source(Some(gpu), move || Gpu::indexed(load()?, first, count))));
    first + count
}
