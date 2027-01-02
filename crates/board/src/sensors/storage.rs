// SPDX-License-Identifier: GPL-3.0-or-later
use super::{native, record};
use nocue_core::sensor::{SensorInfo, SensorKind, SensorSource, Values};
use std::{
    collections::BTreeMap,
    mem::offset_of,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Storage::FileSystem::{BusTypeAta, BusTypeNvme, BusTypeSata},
    System::Ioctl::{
        DEVICE_SEEK_PENALTY_DESCRIPTOR, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_ID, STORAGE_TEMPERATURE_DATA_DESCRIPTOR,
        STORAGE_TEMPERATURE_INFO, StorageAdapterTemperatureProperty, StorageDeviceProperty, StorageDeviceSeekPenaltyProperty,
        StorageDeviceTemperatureProperty,
    },
};

const INTERVAL: Duration = Duration::from_secs(5);
const RESCAN: Duration = Duration::from_secs(60);

pub(super) trait Disk {
    fn query(&self, property: STORAGE_PROPERTY_ID, buf: &mut [u8]) -> Option<usize>;
}

fn descriptor<'a, T>(disk: &impl Disk, property: STORAGE_PROPERTY_ID, buf: &'a mut [u8]) -> Option<&'a [u8]> {
    let returned = disk.query(property, buf)?;
    let data = buf.get(..returned)?;
    let version = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
    let size = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?) as usize;
    if version != size_of::<T>() || size < version {
        return None;
    }
    data.get(..size)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ssd {
    Nvme,
    Ata,
}

fn identifier(data: &[u8]) -> Option<u128> {
    let field = |start: usize| {
        let offset = u32::from_le_bytes(data.get(start..start + 4)?.try_into().ok()?) as usize;
        if offset < offset_of!(STORAGE_DEVICE_DESCRIPTOR, RawDeviceProperties) {
            return None;
        }
        let tail = data.get(offset..)?;
        let bytes = tail.get(..tail.iter().position(|&b| b == 0)?)?.trim_ascii();
        (!bytes.is_empty() && bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ')).then_some(bytes)
    };
    let model = field(offset_of!(STORAGE_DEVICE_DESCRIPTOR, ProductIdOffset))?;
    let serial = field(offset_of!(STORAGE_DEVICE_DESCRIPTOR, SerialNumberOffset))?;
    if serial.iter().all(|&b| b == b'0') || serial.eq_ignore_ascii_case(b"unknown") {
        return None;
    }
    // Never put a hardware serial into a setting, exported snapshot or diagnostic.
    let hash = crate::pawn::sha256(&[model, &[0], serial].concat())?;
    Some(u128::from_be_bytes(hash.get(..16)?.try_into().ok()?))
}

fn solid_state(disk: &impl Disk) -> Option<(Ssd, u128)> {
    let mut buf = [0; 4096];
    let data = descriptor::<STORAGE_DEVICE_DESCRIPTOR>(disk, StorageDeviceProperty, &mut buf)?;
    if *data.get(offset_of!(STORAGE_DEVICE_DESCRIPTOR, DeviceType))? != 0
        || *data.get(offset_of!(STORAGE_DEVICE_DESCRIPTOR, RemovableMedia))? != 0
    {
        return None;
    }
    let start = offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType);
    let bus = i32::from_le_bytes(data.get(start..start + 4)?.try_into().ok()?);
    if bus == BusTypeNvme.0 {
        return Some((Ssd::Nvme, identifier(data)?));
    }
    if ![BusTypeAta.0, BusTypeSata.0].contains(&bus) {
        return None;
    }
    let id = identifier(data)?;
    let penalty = descriptor::<DEVICE_SEEK_PENALTY_DESCRIPTOR>(disk, StorageDeviceSeekPenaltyProperty, &mut buf)?;
    (*penalty.get(offset_of!(DEVICE_SEEK_PENALTY_DESCRIPTOR, IncursSeekPenalty))? == 0).then_some((Ssd::Ata, id))
}

fn temperature(disk: &impl Disk, property: STORAGE_PROPERTY_ID) -> Option<f64> {
    let mut buf = [0; 4096];
    let data = descriptor::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>(disk, property, &mut buf)?;
    let offset = offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, InfoCount);
    let count = usize::from(u16::from_le_bytes(data.get(offset..offset + 2)?.try_into().ok()?));
    let entries = data.get(offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, TemperatureInfo)..)?;
    let (sensors, _) = entries.as_chunks::<{ size_of::<STORAGE_TEMPERATURE_INFO>() }>();
    // Index zero can be a composite. Report the hottest valid reading, regardless of driver order.
    sensors
        .get(..count)?
        .iter()
        .filter_map(|entry| {
            let start = offset_of!(STORAGE_TEMPERATURE_INFO, Temperature);
            let celsius = i16::from_le_bytes(entry.get(start..start + 2)?.try_into().ok()?);
            (1..=150).contains(&celsius).then_some(celsius)
        })
        .max()
        .map(f64::from)
}

fn reading(number: u32, id: u128, disk: &impl Disk, kind: Ssd) -> Option<(SensorInfo, f64)> {
    let (id, name, value) = if let Some(value) = temperature(disk, StorageDeviceTemperatureProperty) {
        (format!("ssd.d{id:032x}.temperature"), format!("SSD {number} temperature (hottest)"), value)
    } else if kind == Ssd::Nvme {
        // An NVMe controller may only support a controller-wide temperature. Never substitute it under a namespace's ID.
        let value = temperature(disk, StorageAdapterTemperatureProperty)?;
        (format!("ssd.d{id:032x}.controller.temperature"), format!("SSD {number} controller temperature (hottest)"), value)
    } else {
        return None;
    };
    Some((SensorInfo::new(id, name, SensorKind::Temperature), value))
}

type Snapshot = (Instant, Vec<(SensorInfo, f64)>);

#[derive(Default)]
struct Inventory {
    scanned: Option<Instant>,
    numbers: Vec<u32>,
}

impl Inventory {
    fn sample<D: Disk>(&mut self, at: Instant, discover: impl Fn() -> Vec<u32>, open: impl Fn(u32) -> Option<D>) -> Snapshot {
        let scan = self.scanned.is_none_or(|last| at.saturating_duration_since(last) >= RESCAN);
        if scan {
            self.numbers = discover();
            self.scanned = Some(at);
        }
        let mut readings = BTreeMap::new();
        // A cached Windows disk number may have been reused even between two
        // scans. Recheck the descriptor on the same short-lived handle as the sample.
        self.numbers.retain(|&number| {
            let Some(disk) = open(number) else { return !scan };
            let Some((kind, id)) = solid_state(&disk) else { return false };
            // Even if just one of two identical descriptors has a temperature,
            // it is unsafe to let it claim the shared ID.
            readings.entry(id).and_modify(|value| *value = None).or_insert_with(|| reading(number, id, &disk, kind));
            true
        });
        (at, readings.into_values().flatten().collect())
    }
}

pub(super) struct Drives {
    _lifetime: Sender<()>,
    reports: Receiver<Snapshot>,
    latest: Option<Snapshot>,
}

impl Drives {
    pub(super) fn start() -> Option<Self> {
        Self::with_discovery(native::disks, native::open_disk)
    }

    fn with_discovery<D: Disk>(
        discover: impl Fn() -> Vec<u32> + Send + 'static,
        open: impl Fn(u32) -> Option<D> + Send + 'static,
    ) -> Option<Self> {
        // Storage stacks can block for seconds. Never wait on a drive in the host's shared sensor loop.
        let (lifetime, stop) = mpsc::channel();
        let (send, reports) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("SSD temperatures".into())
            .spawn(move || {
                let mut inventory = Inventory::default();
                loop {
                    let sample = inventory.sample(Instant::now(), &discover, &open);
                    if send.send(sample).is_err() || stop.recv_timeout(INTERVAL) != Err(RecvTimeoutError::Timeout) {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { _lifetime: lifetime, reports, latest: None })
    }

    fn read_at(&mut self, values: &mut Values, now: Instant) {
        if let Some((_, readings)) = &self.latest {
            for (info, _) in readings {
                values.remove(&info.id);
            }
        }
        match self.reports.try_recv() {
            Ok(report) => self.latest = Some(report),
            Err(TryRecvError::Disconnected) => self.latest = None,
            Err(TryRecvError::Empty) => {}
        }
        // Allow one host tick to deliver the next report. A failed read replaces the old sample immediately.
        if let Some((at, readings)) = &self.latest {
            if now.saturating_duration_since(*at) >= INTERVAL + Duration::from_secs(1) {
                self.latest = None;
                return;
            }
            for (info, value) in readings {
                record(values, &info.id, Some(*value));
            }
        }
    }
}

impl SensorSource for Drives {
    fn sensors(&self) -> Vec<SensorInfo> {
        self.latest.as_ref().map(|(_, readings)| readings.iter().map(|(info, _)| info.clone()).collect()).unwrap_or_default()
    }

    fn read_into(&mut self, values: &mut Values) {
        self.read_at(values, Instant::now());
    }
}

#[cfg(test)]
mod tests;
