// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::cell::RefCell;
use windows::Win32::Storage::FileSystem::BusTypeUsb;

#[derive(Default)]
struct Fake {
    device: Vec<u8>,
    penalty: Vec<u8>,
    temperatures: Vec<u8>,
    controller: Vec<u8>,
    queries: RefCell<Vec<STORAGE_PROPERTY_ID>>,
}

impl Disk for Fake {
    fn query(&self, property: STORAGE_PROPERTY_ID, buf: &mut [u8]) -> Option<usize> {
        self.queries.borrow_mut().push(property);
        let data = if property == StorageDeviceProperty {
            &self.device
        } else if property == StorageDeviceSeekPenaltyProperty {
            &self.penalty
        } else if property == StorageDeviceTemperatureProperty {
            &self.temperatures
        } else if property == StorageAdapterTemperatureProperty {
            &self.controller
        } else {
            panic!("unexpected storage property");
        };
        if data.is_empty() {
            return None;
        }
        buf.get_mut(..data.len())?.copy_from_slice(data);
        Some(data.len())
    }
}

fn header(version: u32, size: u32) -> Vec<u8> {
    let mut data = vec![0; size as usize];
    data[..4].copy_from_slice(&version.to_le_bytes());
    data[4..8].copy_from_slice(&size.to_le_bytes());
    data
}

fn device(bus: i32) -> Fake {
    let mut device = header(40, 120);
    device[16..20].copy_from_slice(&40u32.to_le_bytes());
    device[24..28].copy_from_slice(&60u32.to_le_bytes());
    device[28..32].copy_from_slice(&bus.to_le_bytes());
    device[40..46].copy_from_slice(b"Model1");
    device[60..67].copy_from_slice(b"serial1");
    Fake { device, ..Default::default() }
}

fn report(samples: &[i16]) -> Vec<u8> {
    let mut data = header(40, 24 + 16 * samples.len() as u32);
    data[12..14].copy_from_slice(&(samples.len() as u16).to_le_bytes());
    for (index, (&temp, slot)) in samples.iter().zip(data[24..].as_chunks_mut::<16>().0).enumerate() {
        slot[..2].copy_from_slice(&(index as u16).to_le_bytes());
        slot[2..4].copy_from_slice(&temp.to_le_bytes());
    }
    data
}

#[test]
fn nvme_and_non_rotating_ata_only() {
    let mut nvme = device(BusTypeNvme.0);
    assert_eq!(solid_state(&nvme).map(|(kind, _)| kind), Some(Ssd::Nvme));
    assert_eq!(*nvme.queries.borrow(), [StorageDeviceProperty]);
    nvme.device[10] = 1;
    assert_eq!(solid_state(&nvme), None);
    nvme.device[10] = 0;
    nvme.device[8] = 5;
    assert_eq!(solid_state(&nvme), None);
    assert_eq!(solid_state(&device(BusTypeUsb.0)), None);
    for bus in [BusTypeSata, BusTypeAta] {
        let mut drive = device(bus.0);
        assert_eq!(solid_state(&drive), None);
        drive.penalty = header(12, 12);
        assert_eq!(solid_state(&drive).map(|(kind, _)| kind), Some(Ssd::Ata));
        drive.penalty[8] = 1;
        assert_eq!(solid_state(&drive), None);
        drive.penalty.truncate(8);
        assert_eq!(solid_state(&drive), None);
        assert!(!drive.queries.borrow().contains(&StorageDeviceTemperatureProperty));
    }
}

#[test]
fn hottest_sensor_omits_sentinels_and_invalid_temperatures() {
    let mut disk = Fake { temperatures: report(&[46, 47, i16::MIN, 72, 151, i16::MAX, 57]), ..Default::default() };
    assert_eq!(temperature(&disk, StorageDeviceTemperatureProperty), Some(72.0));
    assert_eq!(*disk.queries.borrow(), [StorageDeviceTemperatureProperty]);
    disk.temperatures = report(&[0, i16::MIN, 151, -2]);
    assert_eq!(temperature(&disk, StorageDeviceTemperatureProperty), None);
    disk.temperatures.clear();
    assert_eq!(temperature(&disk, StorageDeviceTemperatureProperty), None);
}

#[test]
fn nvme_controller_only_has_a_separate_id_and_sata_never_reads_its_adapter() {
    let mut disk = Fake { temperatures: report(&[40, 57]), controller: report(&[60]), ..Default::default() };
    let (info, value) = reading(4, 9, &disk, Ssd::Nvme).unwrap();
    assert_eq!((info.id, value), (format!("ssd.d{:032x}.temperature", 9), 57.0));
    disk.temperatures.clear();
    assert!(reading(4, 9, &disk, Ssd::Ata).is_none());
    assert!(!disk.queries.borrow().contains(&StorageAdapterTemperatureProperty));
    let (info, value) = reading(4, 9, &disk, Ssd::Nvme).unwrap();
    assert_eq!((info.id, value), (format!("ssd.d{:032x}.controller.temperature", 9), 60.0));
}

#[test]
fn invalid_length_count_or_version_never_yields_a_partial_reading() {
    let good = report(&[54, 67]);
    let mut disk = Fake::default();
    for len in 0..good.len() {
        disk.temperatures = good[..len].to_vec();
        assert_eq!(temperature(&disk, StorageDeviceTemperatureProperty), None);
    }
    for (offset, value) in [(0, 0), (0, 39), (4, 40), (4, 255), (12, 0), (12, 255)] {
        disk.temperatures = good.clone();
        disk.temperatures[offset] = value;
        assert_eq!(temperature(&disk, StorageDeviceTemperatureProperty), None);
    }
}

#[test]
fn the_worker_closes_each_drive_before_publishing_its_reading() {
    struct Tracked(Fake, Sender<()>);
    impl Disk for Tracked {
        fn query(&self, property: STORAGE_PROPERTY_ID, buf: &mut [u8]) -> Option<usize> {
            self.0.query(property, buf)
        }
    }
    impl Drop for Tracked {
        fn drop(&mut self) {
            let _ = self.1.send(());
        }
    }

    let (closed, events) = mpsc::channel();
    let drives = Drives::with_discovery(
        || vec![5],
        move |number| {
            assert_eq!(number, 5);
            let mut ssd = device(BusTypeNvme.0);
            ssd.temperatures = report(&[32, 47]);
            Some(Tracked(ssd, closed.clone()))
        },
    )
    .unwrap();
    let timeout = Duration::from_secs(2);
    let (_, sample) = drives.reports.recv_timeout(timeout).unwrap();
    assert_eq!(sample.len(), 1);
    assert_eq!((sample[0].0.name.as_str(), sample[0].1), ("SSD 5 temperature (hottest)", 47.0));
    assert_eq!(events.try_recv(), Ok(()));
}

#[test]
fn identifiers_survive_a_restart_and_disk_renumbering_and_reject_duplicates() {
    let now = Instant::now();
    let disk = |hot| {
        let mut ssd = device(BusTypeNvme.0);
        ssd.device[66] = if hot { b'A' } else { b'B' };
        ssd.temperatures = report(&[if hot { 78 } else { 31 }]);
        Some(ssd)
    };
    let mut inventory = Inventory::default();
    let (_, first) = inventory.sample(now, || vec![0, 1], |number| disk(number == 0));
    let id = &first.iter().find(|(_, t)| *t == 78.0).unwrap().0.id;
    assert!(!id.contains("serial") && !id.contains("Model1"));
    let (_, swapped) = inventory.sample(now + INTERVAL, || panic!("too soon to rescan"), |number| disk(number == 1));
    let (_, restarted) = Inventory::default().sample(now, || vec![1, 0], |number| disk(number == 1));
    for samples in [swapped, restarted] {
        let (info, value) = samples.iter().find(|(info, _)| &info.id == id).unwrap();
        assert!(info.name.starts_with("SSD 1 "));
        assert_eq!(*value, 78.0);
    }
    let (_, duplicates) = inventory.sample(now + RESCAN, || vec![0, 1], |_| disk(true));
    assert!(duplicates.is_empty());
}

#[test]
fn absent_or_broken_descriptor_strings_cannot_become_a_disk_number_alias() {
    for offset in [0_u32, 7, 100, 120, u32::MAX] {
        let mut disk = device(BusTypeNvme.0);
        disk.device[24..28].copy_from_slice(&offset.to_le_bytes());
        assert_eq!(solid_state(&disk), None);
    }
    let mut disk = device(BusTypeNvme.0);
    disk.device[60..].fill(b'A');
    assert_eq!(solid_state(&disk), None);
    disk.device[60..].fill(b'0');
    disk.device[70] = 0;
    assert_eq!(solid_state(&disk), None);
}

#[test]
fn failures_drop_only_the_affected_disk_and_a_stalled_worker_cannot_keep_a_sample_alive() {
    let (lifetime, _stop) = mpsc::channel();
    let (tx, reports) = mpsc::sync_channel(1);
    let mut drives = Drives { _lifetime: lifetime, reports, latest: None };
    let start = Instant::now();
    let at = |secs| start + Duration::from_secs(secs);
    let info = |n| SensorInfo::new(format!("ssd.{n}.temperature"), format!("SSD {n}"), SensorKind::Temperature);
    let mut values = Values::from([("cpu.temperature".into(), 61.0)]);
    tx.send((start, vec![(info(0), 35.0), (info(3), 58.0)])).unwrap();
    drives.read_at(&mut values, start);
    assert_eq!(drives.sensors().len(), 2);
    drives.read_at(&mut values, at(4));
    assert_eq!(values["ssd.0.temperature"], 35.0);
    tx.send((at(5), vec![(info(3), 60.0)])).unwrap();
    drives.read_at(&mut values, at(5));
    assert!(!values.contains_key("ssd.0.temperature"));
    assert_eq!(values["ssd.3.temperature"], 60.0);
    drives.read_at(&mut values, at(11));
    assert!(drives.sensors().is_empty());
    assert_eq!(values.len(), 1);
    tx.send((at(10), vec![(info(0), 50.0)])).unwrap();
    drives.read_at(&mut values, at(16));
    assert_eq!(values.len(), 1);
    tx.send((at(17), vec![(info(0), 50.0)])).unwrap();
    drives.read_at(&mut values, at(17));
    assert_eq!(values["ssd.0.temperature"], 50.0);
    drop(tx);
    drives.read_at(&mut values, at(18));
    assert_eq!(values, Values::from([("cpu.temperature".into(), 61.0)]));
}
