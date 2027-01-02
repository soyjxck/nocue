// SPDX-License-Identifier: GPL-3.0-or-later
//! What depends on how a cooler gets to where it is safe. Everything else is tested with a real family, in `crates/cooler`.
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

use nocue_core::{
    device::{CoolerRescue, CoolingDevice, DeviceError, DeviceResult, Family, Handback, Which},
    hid::{HidConnection, HidInfo, HidSystem},
    limit::Limit,
};

use crate::{Coolers, Model, Safety, Seat, Situation, Voice, coolers::DEAF};

mod identities;

struct Toy(Safety, Arc<AtomicUsize>, Meanwhile);

/// What happens while a cooler is being handed back.
type Meanwhile = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

impl Model for Toy {
    fn name(&self) -> &str {
        "Toy"
    }
    fn is_cooler(&self, _: &HidInfo) -> bool {
        true
    }
    fn describe(&self, _: &HidInfo) -> String {
        "Toy".into()
    }
    fn is_tested(&self, info: &HidInfo) -> bool {
        info.product_id == 0x0c32
    }
    fn prefix(&self) -> &str {
        "toy"
    }
    fn safety(&self) -> Safety {
        self.0
    }
    fn take(&self, _: Voice, seat: Seat, _: &Situation<'_>, _: &Limit) -> DeviceResult<Arc<dyn CoolingDevice>> {
        seat.take();
        Err(DeviceError::lost("Only a toy."))
    }
    fn release(&self, _: &Voice, _: &Limit, _: bool, _: &dyn Fn() -> bool) -> DeviceResult<bool> {
        self.1.fetch_add(1, SeqCst);
        let happens = self.2.lock().unwrap().clone();
        if let Some(happens) = happens {
            happens();
        }
        Ok(true)
    }
    fn is_sign_of_control(&self, _: &HidInfo, _: &[u8]) -> bool {
        true
    }
}

#[derive(Default)]
struct Usb {
    devices: Mutex<Vec<HidInfo>>,
    scan_failed: AtomicBool,
    opened: AtomicUsize,
    /// Another program talks to every cooler, and Windows copies the replies to everybody.
    is_busy: Arc<AtomicBool>,
    closed: Arc<AtomicUsize>,
}
impl HidSystem for Usb {
    fn enumerate(&self, _: u16) -> DeviceResult<Vec<HidInfo>> {
        if self.scan_failed.load(SeqCst) {
            return Err(DeviceError::lost("Simulated enumeration failure."));
        }
        Ok(self.devices.lock().unwrap().clone())
    }
    fn open(&self, info: &HidInfo) -> DeviceResult<Box<dyn HidConnection>> {
        self.opened.fetch_add(1, SeqCst);
        Ok(Box::new(Line(info.clone(), self.is_busy.clone(), self.closed.clone(), false.into())))
    }
}
struct Line(HidInfo, Arc<AtomicBool>, Arc<AtomicUsize>, AtomicBool);
impl HidConnection for Line {
    fn info(&self) -> &HidInfo {
        &self.0
    }
    fn write(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        Ok(())
    }
    fn read(&self, report: &mut [u8], _: &Limit) -> DeviceResult<usize> {
        if self.1.load(SeqCst) { Ok(report.len()) } else { Err(DeviceError::timeout("Nothing.")) }
    }
    fn set_feature(&self, _: &[u8], _: &Limit) -> DeviceResult<()> {
        Ok(())
    }
    fn get_feature(&self, _: &mut [u8], _: &Limit) -> DeviceResult<()> {
        Ok(())
    }
    fn discard_input(&self) -> DeviceResult<()> {
        Ok(())
    }
    fn close(&self) {
        // Once is enough, and twice does no harm.
        if !self.3.swap(true, SeqCst) {
            self.2.fetch_add(1, SeqCst);
        }
    }
}

fn info(path: &str, serial: Option<&str>) -> HidInfo {
    HidInfo {
        path: path.into(),
        vendor_id: 0x1b1c,
        product_id: 1,
        interface: None,
        usage_page: 0,
        usage: 0,
        input_len: 8,
        output_len: 8,
        feature_len: 0,
        serial: serial.map(Into::into),
    }
}

/// One cooler that its owner has allowed, and how often it was told to look after itself.
fn toy(safety: Safety) -> (Coolers<Toy>, Arc<Usb>, Arc<AtomicUsize>) {
    let usb = Arc::<Usb>::default();
    usb.devices.lock().unwrap().push(info("toy", Some("A")));
    let told = Arc::<AtomicUsize>::default();
    let coolers = Coolers::new(Toy(safety, told.clone(), Arc::default()), usb.clone());
    coolers.permit(Some(&BTreeMap::from([("toy:A".to_owned(), true)])));
    (coolers, usb, told)
}
fn limit() -> Limit {
    Limit::time_only(Duration::from_secs(2))
}

/// Only A was known before the handback started. Neither A nor B will answer until the other
/// has been told. This also exercises parallel listening on a second pass with both now known.
#[test]
fn a_stalled_known_cooler_does_not_block_discovery_or_release_of_another() {
    let usb = Arc::<Usb>::default();
    usb.devices.lock().unwrap().push(info("a", Some("A")));
    let told = Arc::<AtomicUsize>::default();
    let calls = told.clone();
    let wait: Meanwhile = Arc::new(Mutex::new(Some(Arc::new(move || {
        let start = Instant::now();
        while calls.load(SeqCst) < 2 && start.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(calls.load(SeqCst), 2);
    }))));
    let coolers = Coolers::new(Toy(Safety::Asked, told.clone(), wait), usb.clone());
    coolers.permit(Some(&[("toy:A".to_owned(), true), ("toy:B".to_owned(), true)].into()));
    assert_eq!(coolers.find().unwrap().len(), 1);
    usb.devices.lock().unwrap().push(info("b", Some("B")));
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    told.store(0, SeqCst);
    coolers.distrust();
    let which = Which::Silent { since: Instant::now(), patience: Duration::ZERO };
    assert_eq!(coolers.hand_back(which, &limit()), Handback::Listening);
    assert_eq!(coolers.hand_back(which, &limit()), Handback::Done { rescued: true });
    assert_eq!(told.load(SeqCst), 2);
}

/// A second connection could be the end of it.
#[test]
fn nobody_ever_opens_one_that_is_safe_for_ever() {
    let (coolers, usb, told) = toy(Safety::Lasting);
    let since = Instant::now();
    let seat = coolers.take_seat("toy");
    for _ in 0..2 {
        coolers.distrust();
        for which in [Which::All, Which::Others, Which::Unheard { since }, Which::Silent { patience: Duration::ZERO, since }] {
            assert_eq!(coolers.hand_back(which, &limit()), Handback::Done { rescued: false });
            assert_eq!(coolers.hand_back(which, &limit()), Handback::Done { rescued: false });
        }
        assert_eq!(coolers.hand_back_one("toy:A", &limit()), Handback::Done { rescued: false });
        assert!(!coolers.is_concerned());
        // It has gone, and nobody has to worry about it.
        usb.devices.lock().unwrap().clear();
    }
    drop(seat);
    assert_eq!((usb.opened.load(SeqCst), told.load(SeqCst)), (0, 0));
}

/// Its owner has chosen how fast it runs without noCUE. Nobody tells it something else after that, unless somebody may have changed it.
#[test]
fn one_that_was_told_how_fast_to_run_is_not_told_again() {
    let (coolers, _, told) = toy(Safety::Told);
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    for which in [Which::All, Which::Others] {
        assert_eq!(coolers.hand_back(which, &limit()), Handback::Done { rescued: false });
    }
    assert_eq!(told.load(SeqCst), 1);
    coolers.distrust();
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    // One that says itself what it does is asked every time.
    let (coolers, _, told) = toy(Safety::Asked);
    for _ in 0..3 {
        coolers.hand_back(Which::All, &limit());
    }
    assert_eq!(told.load(SeqCst), 3);
}

#[test]
fn whatever_its_owner_has_not_allowed_is_left_alone() {
    for safety in [Safety::Asked, Safety::Told, Safety::Lasting] {
        let (coolers, usb, _) = toy(safety);
        coolers.permit(Some(&BTreeMap::new()));
        assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: false });
        assert!(coolers.open("toy:A", &Default::default(), &limit()).is_err());
        assert!(!coolers.is_concerned());
        assert_eq!(usb.opened.load(SeqCst), 0);
    }
}

/// From the fourth review: iCUE takes it over after noCUE has told it what is always enough, sets something slower, and hangs.
#[test]
fn one_that_was_told_is_listened_to_while_another_program_may_have_it() {
    for safety in [Safety::Told, Safety::Asked] {
        let (coolers, usb, told) = toy(safety);
        assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
        let listen = || {
            let since = Instant::now();
            loop {
                match coolers.hand_back(Which::Silent { patience: Duration::from_millis(50), since }, &limit()) {
                    Handback::Listening => {}
                    result => return result,
                }
            }
        };
        usb.is_busy.store(true, SeqCst);
        assert_eq!((listen(), told.load(SeqCst)), (Handback::Controlled, 1), "{safety:?}");
        usb.is_busy.store(false, SeqCst);
        assert_eq!((listen(), told.load(SeqCst)), (Handback::Done { rescued: true }, 2), "{safety:?}");
    }
}

/// After a crash without any settings. It is not touched, and nobody may believe that all is well.
#[test]
fn one_of_which_nobody_can_say_whether_it_is_allowed_counts_as_failed() {
    for safety in [Safety::Asked, Safety::Told] {
        let (coolers, usb, told) = toy(safety);
        coolers.permit(None);
        for which in [Which::All, Which::Others, Which::Unheard { since: Instant::now() }] {
            assert_eq!(coolers.hand_back(which, &limit()), Handback::Failed);
        }
        assert_eq!(coolers.hand_back_one("toy:A", &limit()), Handback::Failed);
        assert!(coolers.open("toy:A", &Default::default(), &limit()).is_err());
        assert_eq!((usb.opened.load(SeqCst), told.load(SeqCst)), (0, 0));
        coolers.permit(Some(&BTreeMap::from([("toy:A".to_owned(), true)])));
        assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    }
    let (coolers, ..) = toy(Safety::Lasting);
    coolers.permit(None);
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: false }, "nobody ever has to worry about it");
}

/// What the owner has said about one must not count for another, whatever the order in which Windows finds them.
#[test]
fn two_without_serial_numbers_keep_their_names() {
    let (coolers, usb, _) = toy(Safety::Told);
    let [first, second] = [info(r"\\?\hid#a", None), info(r"\\?\hid#b", None)];
    let named = |devices: &[&HidInfo]| {
        *usb.devices.lock().unwrap() = devices.iter().map(|&info| info.clone()).collect();
        let fresh = Coolers::new(Toy(Safety::Told, Arc::default(), Arc::default()), usb.clone());
        [&coolers, &fresh].map(|coolers| coolers.find().unwrap().into_iter().map(|found| found.id).collect::<Vec<_>>())
    };
    let [ids, same] = named(&[&first, &second]);
    assert_eq!(ids, same);
    assert_eq!(ids, [first.place(), second.place()].map(|place| format!("toy:{place}")));
    assert_eq!(named(&[&second, &first])[1], [ids[1].clone(), ids[0].clone()]);
    assert_eq!(named(&[&second]), [[ids[1].clone()], [ids[1].clone()]]);
    // Windows writes a path in capitals now and then.
    assert_eq!(info(r"\\?\HID#A", None).place(), first.place());
}

/// The number could not be read this time, and then nobody knows whether it is the one that its owner has allowed.
#[test]
fn one_that_does_not_say_its_serial_number_may_be_an_allowed_one() {
    let (coolers, usb, told) = toy(Safety::Told);
    *usb.devices.lock().unwrap() = vec![info("toy", None)];
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Failed);
    // The allowed one is there, so this must be another one.
    *usb.devices.lock().unwrap() = vec![info("toy", Some("A")), info("other", None)];
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    assert_eq!(told.load(SeqCst), 1);
    // And so it is if none was allowed, or only one that never says a number.
    for control in [BTreeMap::new(), [("toy:A".to_owned(), false)].into(), [(format!("toy:{}", info("gone", None).place()), true)].into()] {
        let coolers = Coolers::new(Toy(Safety::Told, told.clone(), Arc::default()), usb.clone());
        *usb.devices.lock().unwrap() = vec![info("other", None)];
        coolers.permit(Some(&control));
        assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: false }, "{control:?}");
    }
    assert_eq!(told.load(SeqCst), 1);
}

/// The PC was asleep, or everybody was busy with something else. Whatever was said meanwhile nobody has heard, so silence means nothing.
#[test]
fn whoever_did_not_listen_for_a_while_begins_again() {
    let (coolers, _, told) = toy(Safety::Asked);
    let which = Which::Silent { patience: Duration::from_millis(100), since: Instant::now() };
    assert_eq!(coolers.hand_back(which, &limit()), Handback::Listening);
    std::thread::sleep(DEAF + Duration::from_millis(50));
    assert_eq!((coolers.hand_back(which, &limit()), told.load(SeqCst)), (Handback::Listening, 0));
    std::thread::sleep(Duration::from_millis(110));
    assert_eq!((coolers.hand_back(which, &limit()), told.load(SeqCst)), (Handback::Done { rescued: true }, 1));
}

/// Somebody has put another one in the place where the last one was, and it is asked for itself.
#[test]
fn nobody_answers_for_the_next_one_in_its_place() {
    let (coolers, usb, told) = toy(Safety::Asked);
    coolers.permit(Some(&["toy:A", "toy:B"].map(|id| (id.to_owned(), true)).into()));
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    coolers.distrust();
    *usb.devices.lock().unwrap() = vec![info("toy", Some("B"))];
    let before = told.load(SeqCst);
    coolers.hand_back(Which::All, &limit());
    assert_eq!(told.load(SeqCst), before + 2, "what is there was asked for the one that is gone, and once more for itself");
}

/// It could have been taken over right after it has said that it is safe, and before anybody has written that down.
#[test]
fn a_confirmation_does_not_cover_what_came_after_the_question() {
    let meanwhile = Meanwhile::default();
    let (_, usb, told) = toy(Safety::Told);
    let coolers = Coolers::new(Toy(Safety::Told, told.clone(), meanwhile.clone()), usb);
    coolers.permit(Some(&[("toy:A".to_owned(), true)].into()));
    let same = coolers.clone();
    *meanwhile.lock().unwrap() = Some(Arc::new(move || same.distrust()));
    coolers.hand_back(Which::All, &limit());
    assert!(coolers.is_concerned());
    *meanwhile.lock().unwrap() = None;
    assert_eq!((coolers.hand_back(Which::All, &limit()), told.load(SeqCst)), (Handback::Done { rescued: true }, 2));
    assert!(!coolers.is_concerned());
}

/// noCUE could not take it over. Nobody has to wait until the attempt to put that right comes to an end.
#[test]
fn a_cooler_that_could_not_be_taken_over_is_everybodys_business() {
    let meanwhile = Meanwhile::default();
    let (_, usb, told) = toy(Safety::Asked);
    let coolers = Coolers::new(Toy(Safety::Asked, told.clone(), meanwhile.clone()), usb);
    coolers.permit(Some(&[("toy:A".to_owned(), true)].into()));
    let (same, seen) = (coolers.clone(), Arc::new(Mutex::new(None)));
    let result = seen.clone();
    *meanwhile.lock().unwrap() = Some(Arc::new(move || {
        // Only the first time: the way back of the attempt itself.
        let mut result = result.lock().unwrap();
        if result.is_none() {
            *result = Some(Handback::Failed);
            drop(result);
            *seen.lock().unwrap() = Some(same.hand_back(Which::Others, &limit()));
        }
    }));
    assert!(coolers.open("toy:A", &Default::default(), &limit()).is_err());
    assert_eq!(told.load(SeqCst), 2, "somebody else has looked after it meanwhile");
}

/// A handle that listens is of no use any more once somebody has something to say, and it would stay open for ever.
#[test]
fn nobody_goes_on_listening_after_he_has_spoken() {
    let (coolers, usb, _) = toy(Safety::Asked);
    let which = Which::Silent { patience: Duration::from_secs(9), since: Instant::now() };
    assert_eq!(coolers.hand_back(which, &limit()), Handback::Listening);
    assert_eq!((usb.opened.load(SeqCst), usb.closed.load(SeqCst)), (1, 0));
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: true });
    assert_eq!((usb.opened.load(SeqCst), usb.closed.load(SeqCst)), (2, 2));
}

#[test]
fn invalid_serial_uses_the_port_instead_of_another_coolers_consent() {
    for serial in ["A/B", "A\\B", "A\nB", "A\u{85}B", "A@B"] {
        let (coolers, usb, _) = toy(Safety::Asked);
        let device = info("toy", Some(serial));
        let expected = format!("toy:{}", device.place());
        usb.devices.lock().unwrap()[0] = device;
        assert_eq!(coolers.find().unwrap()[0].id, expected);
    }
}

#[test]
fn changing_serials_cannot_exhaust_memory_or_replace_an_outstanding_handback() {
    let (coolers, usb, told) = toy(Safety::Told);
    coolers.find().unwrap();
    let seat = coolers.take_seat("toy");
    seat.leave();
    for i in 1..crate::ledger::MAX_IDENTITIES {
        usb.devices.lock().unwrap()[0] = info("other", Some(&format!("S{i}")));
        assert_eq!(coolers.find().unwrap().len(), 1);
    }
    *usb.devices.lock().unwrap() = vec![info("other", Some("overflow")), info("toy", Some("A"))];
    let found = coolers.find().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, "toy:A");
    assert!(coolers.is_concerned());
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Failed);
    assert_eq!(told.load(SeqCst), 1);
    usb.devices.lock().unwrap().remove(0);
    assert_eq!(coolers.hand_back(Which::All, &limit()), Handback::Done { rescued: false });
    assert!(!coolers.is_concerned());
}
