// SPDX-License-Identifier: GPL-3.0-or-later
//! Regression cases for identity changes while a controller is in custody.

use super::*;

fn tested(path: &str, number: Option<&str>) -> HidInfo {
    HidInfo { product_id: 0x0c32, ..info(path, number) }
}

#[test]
fn a_serial_refusal_survives_a_failed_read_even_on_a_tested_model() {
    for number in [None, Some(""), Some("00000000"), Some("A/B")] {
        let (coolers, usb, told) = toy(Safety::Asked);
        *usb.devices.lock().unwrap() = vec![tested("port", number)];
        coolers.permit(Some(&[("toy:ABC".to_owned(), false)].into()));
        let found = coolers.find().unwrap().pop().unwrap();
        assert!(!found.is_tested);
        assert!(coolers.open(&found.id, &Default::default(), &limit()).is_err());
        assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: false });
        assert_eq!((usb.opened.load(SeqCst), told.load(SeqCst)), (0, 0));
        // A successful read accounts for the refused device on a different port.
        usb.devices.lock().unwrap().push(tested("other", Some("ABC")));
        assert!(coolers.find().unwrap()[0].is_tested);
        assert_eq!(coolers.hand_back(Which::Others, &limit()), Handback::Done { rescued: true });
        assert_eq!(usb.opened.load(SeqCst), 1);
    }
}

#[test]
fn a_port_refusal_survives_the_serial_becoming_readable() {
    let (coolers, usb, _) = toy(Safety::Asked);
    usb.devices.lock().unwrap()[0] = tested("port", None);
    let id = coolers.find().unwrap()[0].id.clone();
    coolers.permit(Some(&[(id, false)].into()));
    usb.devices.lock().unwrap()[0] = tested("port", Some("ABC"));
    assert!(!coolers.find().unwrap()[0].is_tested);
    assert!(coolers.open("toy:ABC", &Default::default(), &limit()).is_err());
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: false });
    assert_eq!(usb.opened.load(SeqCst), 0);
}

#[test]
fn a_late_serial_cannot_start_a_second_loop() {
    let (coolers, usb, _) = toy(Safety::Asked);
    usb.devices.lock().unwrap()[0] = tested("port", None);
    let id = coolers.find().unwrap()[0].id.clone();
    let seat = coolers.take_seat("port");
    usb.devices.lock().unwrap()[0] = tested("PORT", Some("ABC"));
    assert_eq!(coolers.find().unwrap()[0].id, id);
    assert!(coolers.open(&id, &Default::default(), &limit()).is_err());
    assert!(coolers.open("toy:ABC", &Default::default(), &limit()).unwrap().is_none());
    assert_eq!(coolers.hand_back(Which::Others, &limit()), Handback::Done { rescued: false });
    assert_eq!(usb.opened.load(SeqCst), 0);
    seat.leave();
    assert_eq!(coolers.find().unwrap()[0].id, id);
    assert_eq!(coolers.hand_back_one(&id, &limit()), Handback::Done { rescued: true });
    assert_eq!(coolers.find().unwrap()[0].id, "toy:ABC");
    assert!(coolers.confirmed_handbacks().contains(&id));
}

#[test]
fn opening_reserves_the_controller_before_the_driver_takes_its_seat() {
    let ledger = crate::ledger::Ledger::default();
    let update = |s| ledger.update(vec![info("port", s)], "toy", HidInfo::place).0.remove(0);
    let first = update(None);
    let opening = ledger.begin(&first).unwrap();
    let second = update(Some("ABC"));
    assert_eq!(first.id, second.id);
    assert!(ledger.begin(&second).is_none());
    drop(opening);
    let third = update(Some("ABC"));
    assert_eq!(third.id, "toy:ABC");
    assert!(ledger.begin(&first).is_none());
    assert!(ledger.begin(&third).is_some());
}

#[test]
fn an_unreadable_first_scan_after_a_move_does_not_hide_the_returning_serial() {
    let (coolers, usb, told) = toy(Safety::Asked);
    assert_eq!(coolers.find().unwrap()[0].id, "toy:A");
    usb.devices.lock().unwrap()[0] = info("new", None);
    let provisional = coolers.find().unwrap()[0].id.clone();
    usb.devices.lock().unwrap()[0] = info("new", Some("A"));
    assert_eq!(coolers.find().unwrap()[0].id, "toy:A");
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    assert_eq!(told.load(SeqCst), 1);
    assert!(coolers.confirmed_handbacks().contains(&provisional));
}

#[test]
fn a_pending_port_is_retired_only_when_its_cooler_confirms() {
    let (coolers, usb, told) = toy(Safety::Asked);
    let port = format!("toy:{}", usb.devices.lock().unwrap()[0].place());
    coolers.permit(Some(&BTreeMap::new()));
    coolers.recover(&[port.clone(), "toy:lost".to_owned()].into());
    assert_eq!(coolers.find().unwrap()[0].id, "toy:A");
    assert!(coolers.confirmed_handbacks().is_empty());
    assert_eq!(coolers.hand_back_one(&port, &limit()), Handback::Done { rescued: true });
    assert_eq!(told.load(SeqCst), 1);
    assert_eq!(coolers.confirmed_handbacks(), [port, "toy:A".to_owned()]);
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Failed);
    assert!(coolers.is_concerned());
    assert!(coolers.forget_absent("toy:lost"));
    assert!(!coolers.is_concerned());
    coolers.distrust();
    assert!(coolers.confirmed_handbacks().is_empty());
}

#[test]
fn removal_requires_a_fresh_scan_and_no_active_seat() {
    let (coolers, usb, _) = toy(Safety::Asked);
    coolers.find().unwrap();
    let seat = coolers.take_seat("toy");
    usb.devices.lock().unwrap().clear();
    assert!(!coolers.forget_absent("toy:A"));
    seat.leave();
    usb.scan_failed.store(true, SeqCst);
    assert!(!coolers.forget_absent("toy:A"));
    usb.scan_failed.store(false, SeqCst);
    usb.devices.lock().unwrap().push(info("toy", Some("A")));
    assert!(!coolers.forget_absent("toy:A"));
    usb.devices.lock().unwrap().clear();
    assert!(!coolers.forget_absent("other:A"));
    assert!(coolers.forget_absent("toy:A"));
    coolers.distrust();
    assert!(!coolers.is_concerned());
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::NoCooler);
    assert_eq!(usb.opened.load(SeqCst), 0);
    usb.devices.lock().unwrap().push(info("toy", Some("A")));
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
}

#[test]
fn a_different_port_can_exclude_a_pending_location_but_not_a_pending_serial() {
    let (coolers, usb, _) = toy(Safety::Asked);
    let old = format!("toy:{}", info("old", None).place());
    coolers.recover(&[old.clone(), "toy:ABC".into()].into());
    usb.devices.lock().unwrap()[0] = info("new", None);
    assert!(!coolers.forget_absent("toy:ABC"));
    assert!(coolers.forget_absent(&old));
    assert!(coolers.is_concerned());
}

#[test]
fn duplicate_serials_and_placeholders_follow_the_port_across_restarts() {
    for serial in ["SAME", "00000000", "FFFFFFFF"] {
        let (coolers, usb, _) = toy(Safety::Asked);
        let [a, b] = ["a", "b"].map(|path| tested(path, Some(serial)));
        let fresh = || Coolers::new(Toy(Safety::Asked, Arc::default(), Arc::default()), usb.clone());
        let ids = |family: &Coolers<Toy>, devices: Vec<HidInfo>| {
            *usb.devices.lock().unwrap() = devices;
            family.find().unwrap().into_iter().map(|f| f.id).collect::<Vec<_>>()
        };
        let both = ids(&coolers, vec![a.clone(), b.clone()]);
        assert_ne!(both[0], both[1]);
        assert!(both[0].ends_with(&a.place()));
        assert!(both[1].ends_with(&b.place()));
        assert_eq!(ids(&fresh(), vec![b.clone(), a.clone()]), [both[1].clone(), both[0].clone()]);
        assert_eq!(ids(&coolers, vec![b.clone()]), [both[1].clone()]);
        let late = fresh();
        ids(&late, vec![a.clone()]);
        assert_eq!(ids(&late, vec![a.clone(), b.clone()]), both);
        let restarted = fresh();
        restarted.remember_identities(&[both[0].clone()].into());
        assert_eq!(ids(&restarted, vec![b.clone()]), [both[1].clone()]);
        let restarted = fresh();
        restarted.permit(Some(&[(both[0].clone(), true), (both[1].clone(), false)].into()));
        assert_eq!(ids(&restarted, vec![b.clone()]), [both[1].clone()]);
        assert_eq!(restarted.hand_back(Which::All, &limit()), Handback::Done { rescued: false });
        assert_eq!(usb.opened.load(SeqCst), 0);
        assert_eq!(ids(&restarted, vec![b, a]), [both[1].clone(), both[0].clone()]);
        assert_eq!(restarted.hand_back(Which::Others, &limit()), Handback::Done { rescued: true });
        assert_eq!(usb.opened.load(SeqCst), 1);
    }
}

#[test]
fn old_numbered_permissions_do_not_select_a_duplicate_on_a_later_boot() {
    let (coolers, usb, _) = toy(Safety::Asked);
    *usb.devices.lock().unwrap() = vec![tested("port", Some("SAME"))];
    coolers.permit(Some(&[("toy:SAME".into(), true), ("toy:SAME#2".into(), false)].into()));
    let found = coolers.find().unwrap().pop().unwrap();
    assert!(found.id.starts_with("toy:SAME@"));
    assert!(!found.is_tested);
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: false });
    assert_eq!(usb.opened.load(SeqCst), 0);
}

#[test]
fn the_rescue_worker_inherits_the_host_priority_hook() {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let (coolers, _, _) = toy(Safety::Asked);
    coolers.clone().set_rescue_priority(|| {
        CALLS.fetch_add(1, SeqCst);
    });
    coolers.find().unwrap();
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    assert_eq!(CALLS.load(SeqCst), 1);
}
