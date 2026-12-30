// SPDX-License-Identifier: GPL-3.0-or-later
//! Small parts that everything else relies on, each on its own. Every one of these tests is there because somebody broke that part on purpose,
//! and nobody noticed.
use super::*;
use crate::{emergency::LOOPS, everyone::Everyone};
use nocue_core::state::Alert;

#[test]
fn a_loop_that_has_died_is_not_waited_for() {
    let run = Arc::new(Run::new());
    let (first, second) = (run.join(), run.join());
    assert!(first.is_some() && !run.is_parked(ms(20)));
    drop(first);
    assert!(!run.is_parked(ms(20)));
    drop(second);
    assert!(run.is_parked(Duration::ZERO));
}

#[test]
fn whoever_comes_too_late_has_no_part_in_a_run() {
    let run = Arc::new(Run::new());
    run.cancel();
    assert!(run.join().is_none() && run.is_parked(Duration::ZERO));
}

#[test]
fn every_loop_is_watched_by_itself() {
    for stuck in [0, 1, LOOPS - 1] {
        let r = Rig::new();
        r.guard();
        let guard = &r.host.guard;
        guard.debt.raise();
        guard.loops[stuck].beat();
        for look in 1..=URGENT {
            assert!(!r.trace.has("exit"), "loop {stuck}, look {look}");
            // All the others are well.
            guard.loops.iter().enumerate().filter(|(number, _)| *number != stuck).for_each(|(_, pulse)| pulse.beat());
            r.looks(1);
        }
        assert!(r.trace.has("exit"), "loop {stuck}");
    }
}

/// From here on its duties stay as they are if noCUE dies, so somebody has to ask it again.
#[test]
fn a_cooler_that_is_put_in_software_mode_once_more_is_a_new_doubt() {
    let mut r = Rig::new();
    r.guard();
    r.tick();
    let debt = &r.host.guard.debt;
    debt.settle(debt.current());
    r.tick();
    assert!(!r.owes(), "nothing has happened since");
    // It has reset itself.
    r.board.software.store(false, SeqCst);
    r.tick();
    assert!(r.board.software.load(SeqCst) && r.owes());
}

#[test]
fn each_device_has_its_own_alerts() {
    let r = Rig::new();
    let alert = |code: &str| Some(Alert::new(code, AlertLevel::Critical, code));
    r.hub.alert_of("a", "pump", alert("pump-stopped"));
    r.hub.alert_of("b", "pump", alert("pump-silent"));
    r.hub.alert_of("b", "pump", None);
    r.hub.alert_of("c", "pump", None);
    let left: Vec<_> = r.state().alerts.iter().map(|alert| (alert.device_id.clone(), alert.code.clone())).collect();
    assert_eq!(left, [(Some("a".into()), "pump-stopped".into())]);
}

/// A family of coolers that only says what it is told to.
struct Family3 {
    number: usize,
    is_concerned: AtomicBool,
    answer: Mutex<Handback>,
    asked: Asked,
    wait_for: AtomicUsize,
}
impl Family<dyn CoolingDevice> for Family3 {
    fn name(&self) -> &str {
        "Fake"
    }
    fn find(&self) -> DeviceResult<Vec<Found>> {
        Ok(vec![])
    }
    fn open(&self, _: &str, _: &Options, _: &Limit) -> DeviceResult<Option<Arc<dyn CoolingDevice>>> {
        Ok(None)
    }
}
impl CoolerRescue for Family3 {
    fn hand_back(&self, _: Which, limit: &Limit) -> Handback {
        lock(&self.asked).push(self.number);
        while lock(&self.asked).len() < self.wait_for.load(SeqCst) && limit.check().is_ok() {
            thread::sleep(ms(1));
        }
        *lock(&self.answer)
    }
    fn hand_back_one(&self, _: &str, limit: &Limit) -> Handback {
        self.hand_back(Which::All, limit)
    }
    fn is_concerned(&self) -> bool {
        self.is_concerned.load(SeqCst)
    }
    fn permit(&self, _: Option<&BTreeMap<String, bool>>) {}
    fn recover(&self, pending: &std::collections::BTreeSet<String>) {
        self.is_concerned.store(pending.contains(&format!("fake:{}", self.number)), SeqCst);
    }
    fn distrust(&self) {}
}

type Asked = Arc<Mutex<Vec<usize>>>;

fn three() -> (Vec<Arc<Family3>>, Everyone, Asked) {
    let asked = Asked::default();
    let family = |number| {
        Arc::new(Family3 {
            number,
            is_concerned: false.into(),
            answer: Mutex::new(Handback::NoCooler),
            asked: asked.clone(),
            wait_for: 0.into(),
        })
    };
    let all: Vec<_> = (0..3).map(family).collect();
    let everyone = Everyone::new(all.iter().map(|family| family.clone() as Arc<dyn crate::Cooler>).collect());
    (all, everyone, asked)
}

/// At startup only one family may know about a cooler. The others must still get their turn if its driver stalls.
#[test]
fn all_families_begin_before_any_has_to_finish() {
    let (all, everyone, asked) = three();
    everyone.recover(&["fake:0".to_owned()].into());
    assert!(all[0].is_concerned() && !all[1].is_concerned() && !all[2].is_concerned());
    for family in &all {
        family.wait_for.store(all.len(), SeqCst);
        *lock(&family.answer) = Handback::Done { rescued: true };
    }
    let since = Instant::now();
    for which in [Which::All, Which::Silent { patience: SECOND, since }, Which::Unheard { since }, Which::Others] {
        lock(&asked).clear();
        assert_eq!(everyone.hand_back(which, &Limit::time_only(SECOND)), Handback::Done { rescued: true });
        lock(&asked).sort_unstable();
        assert_eq!(*lock(&asked), [0, 1, 2]);
    }
}

#[test]
fn while_a_second_cooler_may_be_resetting_positive_answers_require_another_scan() {
    let (all, _, asked) = three();
    let everyone = Everyone::recovering(all.iter().map(|family| family.clone() as Arc<dyn crate::Cooler>).collect());
    for answer in [Handback::Done { rescued: true }, Handback::Controlled, Handback::NoCooler, Handback::Failed] {
        *lock(&all[0].answer) = answer;
        lock(&asked).clear();
        let expected = match answer {
            Handback::Done { .. } | Handback::Controlled => Handback::Listening,
            _ => answer,
        };
        assert_eq!(everyone.hand_back(Which::All, &Limit::time_only(SECOND)), expected);
        assert_eq!(lock(&asked).len(), all.len());
    }
}

#[test]
fn one_late_confirmation_fails_the_round_without_holding_up_other_families() {
    let (all, everyone, asked) = three();
    all[0].is_concerned.store(true, SeqCst);
    all[0].wait_for.store(4, SeqCst);
    *lock(&all[0].answer) = Handback::Done { rescued: false };
    assert_eq!(everyone.hand_back(Which::All, &Limit::time_only(ms(200))), Handback::Failed);
    lock(&asked).sort_unstable();
    assert_eq!(*lock(&asked), [0, 1, 2]);
}

#[test]
fn the_worst_news_counts() {
    let (all, everyone, _) = three();
    let done = |rescued| Handback::Done { rescued };
    let from_good_to_bad = [Handback::NoCooler, done(false), Handback::Controlled, Handback::Listening, Handback::Failed];
    for (rank, worst) in from_good_to_bad.into_iter().enumerate() {
        for other in &from_good_to_bad[..=rank] {
            for place in 0..3 {
                all.iter().for_each(|family| *lock(&family.answer) = *other);
                *lock(&all[place].answer) = worst;
                assert_eq!(everyone.hand_back(Which::All, &Limit::time_only(SECOND)), worst, "{worst:?} among {other:?}");
                assert_eq!(everyone.hand_back_one("x", &Limit::time_only(SECOND)), worst);
            }
        }
    }
    all.iter().for_each(|family| *lock(&family.answer) = done(false));
    *lock(&all[1].answer) = done(true);
    assert_eq!(everyone.hand_back(Which::All, &Limit::time_only(SECOND)), done(true));
}
