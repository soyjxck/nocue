// SPDX-License-Identifier: GPL-3.0-or-later
//! Firmware handoff tests use only simulated collections. No flashing commands exist here.
use nocue_core::{
    color::Rgb,
    device::{DeviceResult, Family, LightingDevice},
    firmware::{FirmwareControl, FirmwareStore, FirmwareTarget, kind},
    hid::{HidConnection, HidInfo, HidSystem},
    key::{KeyChange, KeyDevice},
    limit::Limit,
    option::Options,
};
use nocue_fakes::{Fault, World};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use super::bench::*;
use crate::{PeripheralFamily, by_product};

#[derive(Default)]
struct Store {
    record: Mutex<Option<FirmwareTarget>>,
    damaged: AtomicBool,
    full: AtomicBool,
}

impl FirmwareStore for Store {
    fn load(&self) -> Result<Option<FirmwareTarget>, String> {
        if self.damaged.load(SeqCst) {
            return Err("damaged".into());
        }
        Ok(self.record.lock().unwrap().clone())
    }

    fn save(&self, target: &FirmwareTarget) -> Result<(), String> {
        if self.full.load(SeqCst) {
            return Err("full".into());
        }
        *self.record.lock().unwrap() = Some(target.clone());
        Ok(())
    }

    fn clear_if(&self, target: &FirmwareTarget) -> Result<(), String> {
        let mut record = self.record.lock().unwrap();
        if self.full.load(SeqCst) || self.damaged.load(SeqCst) || record.as_ref() != Some(target) {
            return Err("Cannot clear firmware pause".into());
        }
        *record = None;
        Ok(())
    }
}

const KATAR: u16 = 0x1BAC;
const ID: &str = "mouse:ABC123";

fn setup(world: &World, store: &Arc<Store>) -> PeripheralFamily {
    PeripheralFamily::with_firmware_store(Arc::new(world.clone()), store.clone())
}

fn denied(family: &PeripheralFamily) {
    denied_id(family, ID);
}

fn denied_id(family: &PeripheralFamily, id: &str) {
    assert!(!family.found_lights().iter().any(|d| d.id == id));
    assert!(!family.found_keys().iter().any(|d| d.id == id));
    // Both roles can restore persistent options when first opened.
    let options = Options::from([(crate::settings::RATE.into(), choice("1000"))]);
    assert!(Family::<dyn LightingDevice>::open(family, id, &options, &soon()).unwrap().is_none());
    assert!(Family::<dyn KeyDevice>::open(family, id, &options, &soon()).unwrap().is_none());
}

fn candidate(family: &PeripheralFamily) -> FirmwareTarget {
    let state = family.status();
    assert_eq!(state.targets.len(), 1);
    state.targets[0].clone()
}

#[test]
fn all_pilots_give_back_their_buttons_and_drain_both_handles_before_acknowledgement() {
    let mut count = 0;
    for pid in (0..=u16::MAX).filter(|pid| kind(*pid).is_some()) {
        count += 1;
        let model = by_product(pid).unwrap();
        let id = if model.keyboard().is_some() { "keyboard:ABC123" } else { ID };
        let width = match pid {
            0x1BC0 => 129,
            0x2B14 => 257,
            0x1B7D => 513,
            0x1BC5 | 0x2B0D | 0x2B0E => 1025,
            _ => 65,
        };
        let world = World::new();
        let toy = Toy::plug_sized(&world, model, infos_of(pid, "ABC123", width), |_| {});
        let store = Arc::<Store>::default();
        let family = setup(&world, &store);
        let keys = family.keys(id);
        let lights = family.lights(id);
        let _hands = Hands::on(&keys);
        let frame = vec![Rgb::BLACK; lights.led_count()];
        eventually("under control", || {
            lights.show(&frame, &soon()).unwrap();
            toy.mode() == 2
        });
        assert_eq!(toy.events.open_count(), 1);
        let target = candidate(&family);
        assert_eq!(target, FirmwareTarget { id: id.into(), pid, version: "2.0.19".into() });
        family.pause(&target).unwrap();
        assert!(toy.is_let_go());
        assert_eq!(toy.mode(), 1);
        assert_eq!(store.load().unwrap(), Some(target.clone()));
        assert!(family.status().problem.is_none());
        toy.main.clear();
        assert!(lights.show(&frame, &soon()).is_err());
        assert!(keys.take_keys(&Default::default(), &soon()).is_err());
        denied_id(&family, id);
        assert!(toy.main.reports().is_empty());
        assert!(family.pause(&target).is_err());
        assert_eq!(family.resume(&target).unwrap(), "2.0.19");
        assert!(toy.is_let_go());
        assert!(store.load().unwrap().is_none());
        let reports = toy.main.reports();
        assert_eq!(reports.len(), 3);
        for (report, property) in reports.iter().zip([3, 0x13, 3]) {
            if matches!(pid, 0x2B0D | 0x2B0E) {
                assert!(report.starts_with(&[0, 0, 1, 0, 2, property]));
            } else {
                assert!(report.starts_with(&[0, 8, 2, property]));
            }
        }
        // A released share cannot be revived by the new session.
        let _new = family.lights(id);
        assert_eq!(candidate(&family), target);
        assert!(lights.show(&frame, &soon()).is_err());
    }
    assert_eq!(count, 25);
}

#[test]
fn vanguard_recovery_rejects_a_changed_report_size_before_opening() {
    for pid in [0x2B0D, 0x2B0E] {
        let world = World::new();
        let model = by_product(pid).unwrap();
        let store = Arc::<Store>::default();
        let toy = Toy::plug_sized(&world, model, infos_of(pid, "ABC123", 1025), |_| {});
        let family = setup(&world, &store);
        let _keys = family.keys("keyboard:ABC123");
        let target = candidate(&family);
        family.pause(&target).unwrap();
        toy.unplug();
        let restarted = setup(&world, &store);
        for width in [65, 513] {
            let other = Toy::plug_sized(&world, model, infos_of(pid, "ABC123", width), |_| {});
            assert!(restarted.resume(&target).is_err());
            assert!(restarted.status().problem.as_deref().unwrap().contains("USB interfaces"));
            assert_eq!(store.load().unwrap().as_ref(), Some(&target));
            assert_eq!(other.main.open_count(), 0);
            other.unplug();
        }
        let same = Toy::plug_sized(&world, model, infos_of(pid, "ABC123", 1025), |_| {});
        assert_eq!(restarted.resume(&target).unwrap(), "2.0.19");
        assert_eq!(same.main.reports().len(), 3);
    }
}

#[test]
fn a_held_keyboard_macro_gets_one_release_before_its_share_expires() {
    let world = World::new();
    let toy = Toy::plug(&world, by_product(0x1B7C).unwrap());
    let family = setup(&world, &Arc::default());
    let keys = family.keys("keyboard:ABC123");
    let _ = keys.next_key(&Limit::time_only(Duration::from_millis(5))).unwrap();
    keys.take_keys(&["g1".to_string()].into(), &soon()).unwrap();
    toy.press(&[131]);
    let down = keys.next_key(&soon()).unwrap().unwrap();
    assert_eq!(down.change, KeyChange::Down);
    family.pause(&candidate(&family)).unwrap();
    assert!(toy.is_let_go());
    let up = keys.next_key(&soon()).unwrap().unwrap();
    assert_eq!((up.key, up.change), (down.key, KeyChange::Up));
    assert!(keys.next_key(&soon()).unwrap_err().is_lost());
}

#[test]
fn restored_pause_survives_unplug_path_change_and_competing_devices() {
    let world = World::new();
    let model = by_product(KATAR).unwrap();
    let toy = Toy::plug(&world, model);
    let store = Arc::<Store>::default();
    let target = {
        let family = setup(&world, &store);
        let _lights = family.lights(ID);
        let target = candidate(&family);
        family.pause(&target).unwrap();
        target
    };
    toy.unplug();
    let family = setup(&world, &store);
    assert_eq!(family.status().paused.as_ref(), Some(&target));
    assert!(family.status().problem.is_some());
    assert!(family.resume(&target).is_err());
    assert!(family.status().problem.as_deref().unwrap().contains("waiting for"));
    let other = Toy::plug_with(&world, model, "DEF456", |_| {});
    let unrelated = Toy::plug_with(&world, by_product(0x1B79).unwrap(), "SABRE02", |_| {});
    let _lights = family.lights("mouse:SABRE02");
    assert!(!unrelated.is_let_go());
    assert!(family.resume(&target).is_err());
    assert!(family.status().problem.as_deref().unwrap().contains("different device"));
    let mut ports = infos(KATAR, "ABC123");
    for port in &mut ports {
        port.path.push_str("-again");
    }
    let new = Toy::plug_sized(&world, model, ports, |target| {
        target.properties.insert(0x13, vec![2, 0, 7, 1]);
    });
    denied(&family);
    assert!(family.resume(&target).is_err());
    assert!(other.main.reports().is_empty() && new.main.reports().is_empty());
    assert!(family.status().problem.as_deref().unwrap().contains("only the original"));
    other.unplug();
    let mut wrong = target.clone();
    wrong.version = "1.0.0".into();
    assert!(family.resume(&wrong).is_err());
    assert!(new.main.reports().is_empty());
    assert_eq!(family.resume(&target).unwrap(), "2.0.263");
    assert!(new.is_let_go());
    assert_eq!(family.lights(ID).identity().firmware.as_deref(), Some("2.0.263"));
}

#[test]
fn refuse_stale_identity_version_and_missing_event_collection() {
    let model = by_product(KATAR).unwrap();
    for serial in ["000000", "1BAC", "A@B", "unknown/name", ""] {
        let world = World::new();
        let _toy = Toy::plug_with(&world, model, serial, |_| {});
        let family = setup(&world, &Arc::default());
        let _lights = family.lights(&family.found_lights()[0].id);
        assert!(family.status().targets.is_empty());
    }
    let world = World::new();
    let toy = Toy::plug(&world, model);
    let family = setup(&world, &Arc::default());
    let _lights = family.lights(ID);
    let target = candidate(&family);
    let second = Toy::plug_with(&world, model, "ABC123", |_| {});
    assert!(family.pause(&target).is_err());
    assert!(family.status().targets.is_empty());
    second.unplug();
    family.found_keys();
    assert_eq!(candidate(&family), target);
    toy.firmware().main().properties.insert(0x13, vec![2, 0, 20, 0]);
    assert!(family.pause(&target).is_err());
    toy.firmware().main().properties.insert(0x13, vec![2, 0, 19, 0]);
    toy.events.unplug();
    assert!(family.pause(&target).is_err());
    assert!(family.status().paused.is_none());
    family.found_keys();
    assert!(family.status().targets.is_empty());
}

#[test]
fn a_missing_ack_bad_mode_or_older_version_leaves_the_reservation_intact() {
    let world = World::new();
    let toy = Toy::plug(&world, by_product(KATAR).unwrap());
    let store = Arc::<Store>::default();
    let family = setup(&world, &store);
    let lights = family.lights(ID);
    let target = candidate(&family);
    lights.show(&vec![Rgb::BLACK; lights.led_count()], &soon()).unwrap();
    assert_eq!(toy.mode(), 2);
    toy.firmware().main().refuse_mode = true;
    assert!(family.pause(&target).is_err());
    assert!(family.status().problem.as_deref().unwrap().contains("normal mode"));
    assert!(toy.is_let_go());
    assert!(family.resume(&target).is_err());
    toy.firmware().main().mode = 3;
    toy.main.clear();
    assert!(family.resume(&target).is_err());
    assert!(toy.main.reports().iter().all(|r| r[2] == 2 && r[3] == 3));
    toy.firmware().main().mode = 1;
    for version in [[0, 0, 0, 0], [1, 99, 255, 255], [2, 0, 9, 0]] {
        toy.firmware().main().properties.insert(0x13, version.to_vec());
        assert!(family.resume(&target).is_err());
        assert_eq!(store.load().unwrap().as_ref(), Some(&target));
        denied(&family);
        assert!(toy.is_let_go());
    }
    toy.firmware().main().properties.insert(0x13, vec![2, 1, 0, 0]);
    assert_eq!(family.resume(&target).unwrap(), "2.1.0");
}

#[test]
fn save_failure_never_grants_browser_access_or_ends_a_pause() {
    let world = World::new();
    let toy = Toy::plug(&world, by_product(KATAR).unwrap());
    let store = Arc::<Store>::default();
    let family = setup(&world, &store);
    let _lights = family.lights(ID);
    let target = candidate(&family);
    store.full.store(true, SeqCst);
    assert!(family.pause(&target).is_err());
    assert!(family.status().paused.is_none());
    assert!(!toy.is_let_go());
    store.full.store(false, SeqCst);
    family.pause(&target).unwrap();
    store.full.store(true, SeqCst);
    assert!(family.resume(&target).is_err());
    denied(&family);
    assert!(family.status().problem.as_deref().unwrap().contains("saved pause"));
    assert_eq!(store.load().unwrap(), Some(target));
    assert!(toy.is_let_go());
}

#[test]
fn a_reset_on_the_last_mode_reply_cannot_end_a_pause() {
    let world = World::new();
    let toy = Toy::plug(&world, by_product(KATAR).unwrap());
    let store = Arc::<Store>::default();
    let family = setup(&world, &store);
    let _lights = family.lights(ID);
    let target = candidate(&family);
    family.pause(&target).unwrap();
    toy.main.clear();
    for fault in [Fault::Pass, Fault::Pass, Fault::UnplugAfterRead] {
        toy.main.fault(fault);
    }
    assert!(family.resume(&target).is_err());
    assert_eq!(toy.main.reports().len(), 3);
    assert!(toy.is_let_go());
    assert_eq!(store.load().unwrap().as_ref(), Some(&target));
    assert_eq!(family.status().paused.as_ref(), Some(&target));
    denied(&family);
    toy.unplug();
    let same = Toy::plug(&world, by_product(KATAR).unwrap());
    assert_eq!(family.resume(&target).unwrap(), target.version);
    assert_eq!(same.main.reports().len(), 3);
}

#[test]
fn conflicting_or_unreadable_collections_block_recovery_before_any_probe() {
    let world = World::new();
    let toy = Toy::plug(&world, by_product(KATAR).unwrap());
    let store = Arc::<Store>::default();
    let family = setup(&world, &store);
    let _lights = family.lights(ID);
    let target = candidate(&family);
    family.pause(&target).unwrap();
    toy.main.clear();
    let extra = HidInfo { path: "extra".into(), usage_page: 1, ..toy.main.info().clone() };
    for info in [
        HidInfo { serial: Some("OTHER12".into()), ..extra.clone() },
        HidInfo { serial: None, ..extra.clone() },
        HidInfo { product_id: 0x1BA6, serial: Some("abc123".into()), ..extra.clone() },
        HidInfo { usage_page: 0, ..extra.clone() },
        HidInfo { path: String::new(), ..extra.clone() },
    ] {
        let other = world.plug(info, nocue_fakes::Bragi::new(nocue_fakes::Format::V1, 65));
        assert!(family.resume(&target).is_err());
        assert!(other.reports().is_empty() && toy.main.reports().is_empty());
        assert_eq!(store.load().unwrap().as_ref(), Some(&target));
        other.unplug();
    }
    let _normal = world.plug(extra, nocue_fakes::Bragi::new(nocue_fakes::Format::V1, 65));
    assert_eq!(family.resume(&target).unwrap(), target.version);
}

#[test]
fn a_changed_or_unreadable_saved_pause_cannot_be_erased_by_a_stale_request() {
    let world = World::new();
    let toy = Toy::plug(&world, by_product(KATAR).unwrap());
    let store = Arc::<Store>::default();
    let family = setup(&world, &store);
    let _lights = family.lights(ID);
    let target = candidate(&family);
    // A successful save is insufficient if it cannot be read back for a restart.
    store.damaged.store(true, SeqCst);
    assert!(family.pause(&target).is_err());
    assert!(toy.is_let_go());
    assert!(family.status().problem.as_deref().unwrap().contains("saved pause"));
    assert_eq!(family.status().paused.as_ref(), Some(&target));
    assert!(family.resume(&target).is_err());
    store.damaged.store(false, SeqCst);
    assert_eq!(store.load().unwrap().as_ref(), Some(&target));
    let other = FirmwareTarget { id: "mouse:PRIVATE".into(), ..target.clone() };
    store.save(&other).unwrap();
    assert!(family.resume(&target).is_err());
    assert!(!family.status().problem.as_deref().unwrap().contains("PRIVATE"));
    denied(&family);
    toy.unplug();
    missing_minute(&family);
    assert!(family.clear(&target).is_err());
    assert_eq!(family.status().paused.as_ref(), Some(&target));
    assert_eq!(store.load().unwrap(), Some(other));
}

#[test]
fn damaged_reservation_blocks_only_pilot_models() {
    let world = World::new();
    let toy = Toy::plug(&world, by_product(KATAR).unwrap());
    let other = Toy::plug_with(&world, by_product(0x1B93).unwrap(), "OTHER56", |_| {});
    let store = Arc::<Store>::default();
    store.damaged.store(true, SeqCst);
    let family = setup(&world, &store);
    assert!(family.status().problem.is_some());
    denied(&family);
    let _lights = family.lights("mouse:OTHER56");
    assert!(!other.is_let_go());
    assert!(toy.main.reports().is_empty());
    assert!(family.status().targets.is_empty());
}

#[test]
fn retries_and_concurrent_opens_never_write_into_the_handoff() {
    let world = World::new();
    let toy = Toy::plug(&world, by_product(KATAR).unwrap());
    let family = setup(&world, &Arc::default());
    let _lights = family.lights(ID);
    let target = candidate(&family);
    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            for _ in 0..50 {
                if let Ok(Some(lamp)) = Family::<dyn LightingDevice>::open(&family, ID, &Options::new(), &soon()) {
                    let _ = lamp.show(&[Rgb::BLACK], &soon());
                }
                thread::yield_now();
            }
        });
        family.pause(&target).unwrap();
        toy.main.clear();
        worker.join().unwrap();
        assert!(toy.is_let_go() && toy.main.reports().is_empty());
    });
}

#[test]
fn an_event_handle_already_opening_must_drain_before_the_browser_gets_permission() {
    struct Slow {
        world: World,
        entered: AtomicBool,
        release: AtomicBool,
    }
    impl HidSystem for Slow {
        fn enumerate(&self, vendor_id: u16) -> DeviceResult<Vec<HidInfo>> {
            self.world.enumerate(vendor_id)
        }

        fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
            if info.usage == crate::EVENTS {
                self.entered.store(true, SeqCst);
                eventually("driver allowed to finish the open", || self.release.load(SeqCst));
            }
            self.world.open(info)
        }
    }
    let hid = Arc::new(Slow { world: World::new(), entered: AtomicBool::new(false), release: AtomicBool::new(false) });
    let toy = Toy::plug(&hid.world, by_product(KATAR).unwrap());
    let family = PeripheralFamily::with_firmware_store(hid.clone(), Arc::<Store>::default());
    let _lights = family.lights(ID);
    let target = candidate(&family);
    thread::scope(|scope| {
        let opening = scope.spawn(|| family.hid.open(toy.events.info()));
        eventually("event open blocked", || hid.entered.load(SeqCst));
        let paused = scope.spawn(|| family.pause(&target));
        eventually("pause persisted and main handle closed", || family.status().paused.is_some() && toy.is_let_go());
        assert!(!paused.is_finished());
        assert!(family.resume(&target).is_err());
        hid.release.store(true, SeqCst);
        assert!(opening.join().unwrap().is_err());
        paused.join().unwrap().unwrap();
        assert!(toy.is_let_go());
    });
}

fn missing_minute(family: &PeripheralFamily) {
    let now = Instant::now();
    family.observe_absence((0..=60).rev().map(|seconds| now - Duration::from_secs(seconds)));
    assert!(family.status().can_clear);
}

#[test]
fn clearing_checks_a_continuous_absence_and_fresh_identity_without_opening_any_device() {
    let world = World::new();
    let toy = Toy::plug(&world, by_product(KATAR).unwrap());
    let store = Arc::<Store>::default();
    let family = setup(&world, &store);
    let _lights = family.lights(ID);
    let target = candidate(&family);
    family.pause(&target).unwrap();
    toy.main.clear();
    assert!(family.clear(&target).is_err());
    assert!(toy.main.reports().is_empty());
    toy.unplug();
    let now = Instant::now();
    family.observe_absence([now - Duration::from_secs(61), now].into_iter());
    assert!(!family.status().can_clear, "a gap cannot count as continuous absence");
    assert!(family.clear(&target).is_err());
    for (pid, serial) in [(KATAR, "ABC123"), (KATAR, "NEW123"), (0x0C0C, "OTHER"), (0xFFFF, "UNKNOWN"), (0x1B93, "ABC123")] {
        // Restart also resets time. A transient reset must never enable recovery.
        let recovered = setup(&world, &store);
        assert!(!recovered.status().can_clear);
        missing_minute(&recovered);
        let reappeared = world.plug(nocue_fakes::info(pid, serial, 65), nocue_fakes::Bragi::new(nocue_fakes::Format::V1, 65));
        // No passive scan since reappearance. Clear itself must refresh this.
        assert!(recovered.clear(&target).is_err());
        assert!(!recovered.status().can_clear);
        assert!(reappeared.reports().is_empty() && reappeared.open_count() == 0);
        reappeared.unplug();
    }
    let recovered = setup(&world, &store);
    missing_minute(&recovered);
    assert!(recovered.clear(&FirmwareTarget { id: "mouse:Other".into(), ..target.clone() }).is_err());
    store.full.store(true, SeqCst);
    assert!(recovered.clear(&target).is_err());
    assert_eq!(store.load().unwrap().as_ref(), Some(&target));
    store.full.store(false, SeqCst);
    recovered.clear(&target).unwrap();
    assert!(recovered.status().is_empty());
    assert!(store.load().unwrap().is_none());
}

#[test]
fn an_unavailable_scan_resets_absence_including_the_final_refresh() {
    #[derive(Default)]
    struct Offline(AtomicBool);
    impl HidSystem for Offline {
        fn enumerate(&self, _: u16) -> DeviceResult<Vec<HidInfo>> {
            if self.0.load(SeqCst) { Err(nocue_core::device::DeviceError::lost("Enumeration failed")) } else { Ok(vec![]) }
        }
        fn open(&self, _: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
            panic!("clearing must never open a device")
        }
    }
    let target = FirmwareTarget { pid: KATAR, id: ID.into(), version: "1.0.4".into() };
    let store = Arc::<Store>::default();
    store.save(&target).unwrap();
    let bus = Arc::<Offline>::default();
    let family = PeripheralFamily::with_firmware_store(bus.clone(), store.clone());
    missing_minute(&family);
    bus.0.store(true, SeqCst);
    assert!(family.clear(&target).is_err());
    assert!(!family.status().can_clear);
    missing_minute(&family);
    assert!(Family::<dyn LightingDevice>::find(&family).is_err());
    assert!(!family.status().can_clear);
    assert_eq!(store.load().unwrap(), Some(target));
}

#[test]
fn a_failed_scan_revokes_the_offer_and_a_changed_event_path_invalidates_readback() {
    #[derive(Default)]
    struct Bus {
        world: World,
        unavailable: AtomicBool,
        change_on_open: AtomicBool,
        changed: AtomicBool,
    }
    impl HidSystem for Bus {
        fn enumerate(&self, vendor: u16) -> DeviceResult<Vec<HidInfo>> {
            if self.unavailable.load(SeqCst) {
                return Err(nocue_core::device::DeviceError::lost("Private error"));
            }
            let mut all = self.world.enumerate(vendor)?;
            if self.changed.load(SeqCst) {
                for port in all.iter_mut().filter(|port| port.usage == crate::EVENTS) {
                    port.path.push_str("-new");
                }
            }
            Ok(all)
        }

        fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
            if info.usage == crate::QUESTIONS && self.change_on_open.swap(false, SeqCst) {
                self.changed.store(true, SeqCst);
            }
            self.world.open(info)
        }
    }

    let bus = Arc::<Bus>::default();
    let toy = Toy::plug(&bus.world, by_product(KATAR).unwrap());
    let store = Arc::<Store>::default();
    let family = PeripheralFamily::with_firmware_store(bus.clone(), store.clone());
    let _lights = family.lights(ID);
    let target = candidate(&family);
    bus.unavailable.store(true, SeqCst);
    assert!(!family.pause(&target).unwrap_err().contains("Private"));
    assert!(family.status().targets.is_empty());
    assert!(store.load().unwrap().is_none());
    bus.unavailable.store(false, SeqCst);
    family.found_keys();
    assert_eq!(candidate(&family), target);
    bus.change_on_open.store(true, SeqCst);
    assert!(family.pause(&target).is_err());
    assert!(toy.is_let_go());
    assert_eq!(store.load().unwrap().as_ref(), Some(&target));
    denied(&family);
    // The new collection is stable on this separate verification attempt.
    assert_eq!(family.resume(&target).unwrap(), target.version);
}

#[test]
fn retry_an_unreadable_reservation_without_forgetting_a_real_pause() {
    for paused in [false, true] {
        let world = World::new();
        let toy = Toy::plug(&world, by_product(KATAR).unwrap());
        let store = Arc::<Store>::default();
        let record = paused.then(|| FirmwareTarget { pid: KATAR, id: ID.into(), version: "2.0.19".into() });
        *store.record.lock().unwrap() = record.clone();
        store.damaged.store(true, SeqCst);
        let family = setup(&world, &store);
        denied(&family);
        store.damaged.store(false, SeqCst);
        family.retry_firmware_now();
        eventually("reservation reloaded", || {
            let visible = !family.found_lights().is_empty();
            if paused { family.status().paused == record } else { visible && family.status().problem.is_none() }
        });
        if paused {
            denied(&family);
        }
        assert!(toy.main.reports().is_empty());
    }
}
