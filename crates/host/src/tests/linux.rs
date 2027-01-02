// SPDX-License-Identifier: GPL-3.0-or-later
//! On Linux noCUE only watches. What the user has allowed or set has no say in that: whatever could write to a device is not let in.
use super::{workers::parts, *};
use crate::{Factory, Memory, Parts, READ_ONLY, monitor_factory, monitor_linux, only_reads};
use nocue_core::firmware::{FirmwareControl, FirmwareState, FirmwareTarget};

/// A driver that nobody may even ask what is there.
struct Driver;
impl<T: ?Sized> Family<T> for Driver {
    fn name(&self) -> &str {
        "Driver"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        unreachable!()
    }
    fn open(&self, _: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<T>>> {
        unreachable!()
    }
}
struct ReadOnly;
impl Family<dyn MeterDevice> for ReadOnly {
    fn is_read_only(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        "Monitor"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        unreachable!()
    }
    fn open(&self, _: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn MeterDevice>>> {
        unreachable!()
    }
}
impl FirmwareControl for Driver {
    fn status(&self) -> FirmwareState {
        unreachable!()
    }
    fn pause(&self, _: &FirmwareTarget) -> Result<(), String> {
        unreachable!()
    }
    fn resume(&self, _: &FirmwareTarget) -> Result<String, String> {
        unreachable!()
    }
}

fn factory(coolers: fn() -> Vec<Arc<dyn crate::Cooler>>) -> Factory {
    Factory {
        coolers,
        parts: |_| unreachable!(),
        lock: |_| unreachable!(),
        memory: Memory { read: || unreachable!(), write: |_| unreachable!() },
        purge: || unreachable!(),
        log_error: |_| unreachable!(),
    }
}

#[test]
fn a_cooler_is_refused_before_anything_starts() {
    let factory = factory(|| {
        let rig = nocue_cooler::fake::Rig::new();
        vec![Arc::new(rig.connector_for(rig.hid.clone()))]
    });
    assert_eq!(monitor_linux(factory), Err(READ_ONLY.into()));
}

#[test]
fn the_runtime_cannot_get_a_different_list_from_the_factory() {
    static CHECKED: AtomicBool = AtomicBool::new(false);
    let factory = factory(|| {
        assert!(!CHECKED.swap(true, SeqCst));
        Vec::new()
    });
    let checked = monitor_factory(factory).unwrap();
    assert!(CHECKED.load(SeqCst));
    assert!((checked.coolers)().is_empty());
}

#[test]
fn only_what_reads_is_let_in() {
    let r = Rig::new();
    for parts in [
        Parts { meters: vec![Arc::new(Driver)], ..parts(&r) },
        Parts { meters: vec![Arc::new(ReadOnly), Arc::new(Driver)], ..parts(&r) },
        Parts { lights: vec![Arc::new(Driver)], ..parts(&r) },
        Parts { screens: vec![Arc::new(Driver)], ..parts(&r) },
        Parts { keys: vec![Arc::new(Driver)], ..parts(&r) },
        Parts { firmware: Some(Arc::new(Driver)), ..parts(&r) },
    ] {
        assert_eq!(only_reads(&parts, &r.hub), Err(READ_ONLY.into()));
        assert!(!r.hub.read_only.load(SeqCst));
    }
    assert_eq!(only_reads(&Parts { meters: vec![Arc::new(ReadOnly)], ..parts(&r) }, &r.hub), Ok(()));
    assert!(r.hub.read_only.load(SeqCst));
}
