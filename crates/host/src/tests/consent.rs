// SPDX-License-Identifier: GPL-3.0-or-later
//! What the owner of a cooler has allowed, for those who come after a crash, or without settings that anybody can read.
use super::{api::Store, *};
use crate::{
    Answers, Factory, Memory,
    command::{Effort, everyone, free},
    consent::Consent,
};
use nocue_cooler::fake;
use std::sync::OnceLock;

/// Nobody has tried this model, so its owner had to agree.
const UNTRIED: u16 = 0x0c1c;
const ID: &str = "commander-core:ABC123";

static RIG: OnceLock<fake::Rig> = OnceLock::new();
static MEMORY: Mutex<Result<CoolerMemory, String>> = Mutex::new(Err(String::new()));

/// `rescue`, `release`, `stop` and `uninstall` are new processes that know nothing of the one that died.
#[test]
fn whoever_comes_after_a_crash_knows_what_was_allowed() {
    let rig = RIG.get_or_init(|| fake::Rig::pid(UNTRIED));
    let factory = Factory {
        coolers: || RIG.get().map(|rig| Arc::new(rig.connector_for(rig.hid.clone())) as Arc<dyn crate::Cooler>).into_iter().collect(),
        memory: Memory { read: || lock(&MEMORY).clone(), write: |_| panic!("only the service writes") },
        parts: |_| panic!("unneeded parts"),
        lock: |_| panic!("unneeded lock"),
        purge: || panic!("nothing is deleted"),
        log_error: |_| panic!("no error"),
    };
    let effort = |time| Effort { time: ms(time), none: Some(SECOND * 60), stuck: SECOND * 5 };
    let rescue = |time| {
        let sent = rig.hid.opened().len();
        let says = free(&everyone(&factory), || Which::All, effort(time));
        (says, rig.hid.opened().len() - sent, rig.controller.mode())
    };
    // It has died, and the fans go on with whatever it said last.
    std::mem::forget(rig.connect());
    let software = rig.controller.mode();
    assert!(software != 1);
    assert_eq!(rescue(700), (false, 0, software), "nobody can say whether noCUE had it, so nobody may say that all is well");
    *lock(&MEMORY) = Ok(CoolerMemory::default());
    assert_eq!(rescue(3000), (true, 0, software), "noCUE never had it, so this is somebody else's");
    *lock(&MEMORY) = Ok(answers(&[(ID, true)]));
    let (says, opened, mode) = rescue(4000);
    assert_eq!((says, mode), (true, 1));
    assert!(opened > 0);
}

fn answers(list: &[(&str, bool)]) -> CoolerMemory {
    let allowed: Answers = list.iter().map(|&(id, may)| (id.to_owned(), may)).collect();
    CoolerMemory { allowed, ..Default::default() }
}

#[test]
fn a_resetting_core_cannot_hide_behind_another_controller_after_a_crash() {
    let rig = fake::Rig::new();
    rig.controller.mode.store(2, SeqCst);
    let other = fake::Controller::new(0x0c32, "SECOND");
    *lock(&rig.hid.controllers) = vec![other];
    // No record exists when upgrading from a service which did not track tested models.
    let rescue: Arc<dyn CoolerRescue> = Arc::new(crate::everyone::Everyone::recovering(vec![Arc::new(rig.connector.clone())]));
    let effort = Effort { time: SECOND * 4, none: Some(SECOND * 2), stuck: SECOND };
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(ms(1200));
            lock(&rig.hid.controllers).push(rig.controller.clone());
        });
        assert!(free(&rescue, || Which::All, effort));
        assert_eq!(rig.controller.mode(), 1);
    });
}

#[test]
fn a_new_grant_waits_until_another_process_can_rescue_the_cooler() {
    static REFUSE: AtomicBool = AtomicBool::new(true);
    let write = |_: &CoolerMemory| if REFUSE.load(SeqCst) { Err("No room".into()) } else { Ok(()) };
    for pid in [UNTRIED, 0x0c32] {
        REFUSE.store(true, SeqCst);
        let memory = Memory {
            // The untested model needs an opt-in. The tested model has an earlier opt-out.
            read: if pid == UNTRIED { || Ok(CoolerMemory::default()) } else { || Ok(answers(&[(ID, false)])) },
            write,
        };
        let rig = fake::Rig::pid(pid);
        let store = Store::default();
        let hub = Arc::new(Hub::new(Clock::manual(), Arc::new(NoLog), Consent::recall(memory)));
        store.update(&|config| config.devices.entry(ID.into()).or_default().control = Some(true)).unwrap();
        hub.refresh(&store);
        let connector = Arc::new(rig.connector.clone());
        hub.consent.prepare(&*connector);
        let mut fleet = stack::fleet(&hub, &Guard::new(Arc::new(|| {})), vec![connector]);
        let mut loops = fleet.newcomers();
        loops[0].tick(&Stop::new());
        assert_eq!(rig.controller.mode(), 1);
        assert!(rig.hid.opened().is_empty());
        let state = hub.capture();
        assert!(state.devices[0].connected && !state.devices[0].needs_consent);
        assert!(state.devices[0].problem.as_deref().is_some_and(|p| p.contains("recovery")));

        REFUSE.store(false, SeqCst);
        hub.refresh(&store);
        loops[0].tick(&Stop::new());
        assert_eq!(rig.controller.mode(), 2);
        assert!(hub.capture().devices[0].problem.is_none());
    }
}

#[test]
fn a_no_survives_a_crash_without_canceling_the_handback() {
    static SAVED: Mutex<Option<CoolerMemory>> = Mutex::new(None);
    let memory = Memory {
        read: || Ok(lock(&SAVED).clone().unwrap_or_default()),
        write: |record| {
            *lock(&SAVED) = Some(record.clone());
            Ok(())
        },
    };
    for pid in [UNTRIED, 0x0c32] {
        *lock(&SAVED) = None;
        let rig = fake::Rig::pid(pid);
        let store = Store::default();
        let hub = Arc::new(Hub::new(Clock::manual(), Arc::new(NoLog), Consent::recall(memory)));
        if pid == UNTRIED {
            store.update(&|config| config.devices.entry(ID.into()).or_default().control = Some(true)).unwrap();
        }
        hub.refresh(&store);
        let connector = Arc::new(rig.connector.clone());
        hub.consent.prepare(&*connector);
        let mut fleet = stack::fleet(&hub, &Guard::new(Arc::new(|| {})), vec![connector]);
        let mut loops = fleet.newcomers();
        assert!((memory.read)().unwrap().pending.contains(ID));
        loops[0].tick(&Stop::new());
        assert_eq!(rig.controller.mode(), 2);
        store.update(&|config| config.devices.entry(ID.into()).or_default().control = Some(false)).unwrap();
        hub.refresh(&store);
        let record = (memory.read)().unwrap();
        assert_eq!(record.allowed.get(ID), Some(&false));
        assert!(record.pending.contains(ID));
        // The process dies before its cooling loop sees the change.
        drop(loops);
        let fresh = Arc::new(rig.connector_for(rig.hid.clone()));
        let next = Arc::new(Hub::new(Clock::manual(), Arc::new(NoLog), Consent::recall(memory)));
        next.consent.prepare(&*fresh);
        next.refresh(&Unreadable);
        assert_eq!(lock(&next.settings).config.devices[ID].control, Some(false));
        let limit = || Limit::time_only(SECOND);
        *lock(&rig.hid.controllers) = vec![fake::Controller::new(0x0c32, "SECOND")];
        assert_eq!(fresh.hand_back(Which::All, &limit()), Handback::Failed, "another cooler cannot answer for this one");
        lock(&rig.hid.controllers).push(rig.controller.clone());
        assert!(fresh.open(ID, &Options::new(), &limit()).is_err(), "recovery must never grant control");
        let mut fleet = stack::fleet(&next, &Guard::new(Arc::new(|| {})), vec![fresh.clone()]);
        let mut loops = fleet.newcomers();
        rig.controller.ignore_mode.store(true, SeqCst);
        for cooling in &mut loops {
            cooling.tick(&Stop::new());
        }
        next.refresh(&store);
        assert!((memory.read)().unwrap().pending.contains(ID));
        assert!(next.capture().alerts.iter().any(|alert| alert.code == "release-failed"));
        rig.controller.ignore_mode.store(false, SeqCst);
        for cooling in &mut loops {
            cooling.tick(&Stop::new());
        }
        next.refresh(&store);
        assert_eq!(rig.controller.mode(), 1);
        assert!(!next.capture().alerts.iter().any(|alert| alert.code == "release-failed"));
        assert!(!(memory.read)().unwrap().pending.contains(ID));
        let opens = rig.hid.opened().len();
        for cooling in &mut loops {
            cooling.tick(&Stop::new());
        }
        assert_eq!(opens, rig.hid.opened().len(), "no more messages after it goes back");
        next.consent.finish(&NoLog);
        assert_eq!((memory.read)().unwrap(), answers(&[(ID, false)]));
    }
}

/// They can be damaged, or on a disk that takes its time.
struct Unreadable;
impl SettingsStore for Unreadable {
    fn current(&self) -> Settings {
        Settings { config: Arc::default(), usable: false, problem: None }
    }
    fn update(&self, _: &dyn Fn(&mut NoCueConfig)) -> Result<Settings, String> {
        Err("no".into())
    }
}

#[test]
fn what_was_allowed_counts_without_settings_too() {
    static KEPT: Mutex<Vec<CoolerMemory>> = Mutex::new(Vec::new());
    static IS_FULL: AtomicBool = AtomicBool::new(false);
    let memory = Memory {
        read: || Ok(answers(&[("old", true), ("no", false)])),
        write: |now| {
            if IS_FULL.load(SeqCst) {
                return Err("no room".into());
            }
            lock(&KEPT).push(now.clone());
            Ok(())
        },
    };
    let log = Arc::<Trace>::default();
    let hub = Hub::new(Clock::manual(), log.clone(), Consent::recall(memory));
    let control = |id: &str| lock(&hub.settings).config.devices.get(id).and_then(|device| device.control);
    hub.refresh(&Unreadable);
    assert_eq!((control("old"), control("no"), control("other")), (Some(true), Some(false), None));
    assert!(lock(&KEPT).is_empty() && !lock(&hub.settings).usable, "damaged settings teach nobody anything");

    // The settings count again as soon as somebody can read them, and what they say is kept before anybody acts on it.
    let store = Store::default();
    let allow = |id: &str, control| {
        let device = DeviceConfig { control, ..Default::default() };
        assert!(store.update(&|config| _ = config.devices.insert(id.into(), device.clone())).is_ok());
        hub.refresh(&store);
    };
    allow("new", Some(true));
    allow("unanswered", None);
    assert_eq!((control("old"), control("new")), (None, Some(true)));
    assert_eq!(*lock(&KEPT), [answers(&[("new", true)])], "once for each change");
    hub.refresh(&Unreadable);
    assert_eq!((control("old"), control("new")), (None, Some(true)));
    // The memory does not work any more. That is worth a word, and no reason to forget what the user has said a moment ago.
    IS_FULL.store(true, SeqCst);
    allow("new", Some(false));
    hub.refresh(&Unreadable);
    assert_eq!(control("new"), Some(false));
    assert!(log.all().iter().any(|line| line.contains("no room")), "{:?}", log.all());
    IS_FULL.store(false, SeqCst);
    hub.refresh(&store);
    assert_eq!(lock(&KEPT).last(), Some(&answers(&[("new", false)])), "it is tried again");
}

/// Windows says nothing for ever, and noCUE has to look after its coolers all the same.
#[test]
fn a_memory_that_hangs_costs_a_second() {
    let start = Instant::now();
    let consent = Consent::recall(Memory {
        read: || {
            thread::sleep(SECOND * 8);
            Ok(answers(&[("late", true)]))
        },
        write: |_| Ok(()),
    });
    assert!(consent.known().is_none() && start.elapsed() < SECOND * 3);
}

/// How its owner wants a COMMANDER PRO to run without noCUE is the last thing that its loop says. Whoever looks after that must not think that
/// somebody else could have been there since.
#[test]
fn the_last_word_of_a_loop_counts() {
    for reason in [Reason::Stop, Reason::Suspend, Reason::Shutdown] {
        let mut r = Rig::new();
        r.start();
        until(|| r.trace.has("target"));
        assert!(r.host.halt(reason));
        let all = r.trace.all();
        let goodbye = all.iter().position(|call| call == "onboard");
        assert!(goodbye.is_some_and(|at| at >= r.rescue.doubted.load(SeqCst)), "{reason:?} {} {all:?}", r.rescue.doubted.load(SeqCst));
    }
}

#[test]
fn missing_files_are_not_a_new_owner_and_forgetting_only_retires_one_handback() {
    static KEPT: Mutex<Option<CoolerMemory>> = Mutex::new(None);
    let memory = Memory {
        read: || Ok(CoolerMemory { allowed: [(ID.into(), false)].into(), pending: [ID.into(), "other".into()].into() }),
        write: |record| {
            *lock(&KEPT) = Some(record.clone());
            Ok(())
        },
    };
    let hub = Hub::new(Clock::manual(), Arc::new(NoLog), Consent::recall(memory));
    let store = Store::default();
    assert_eq!(lock(&hub.settings).config.devices[ID].control, Some(false), "before the first read");
    hub.refresh(&store);
    assert_eq!(lock(&hub.settings).config.devices[ID].control, Some(false));
    hub.looked_after_one(ID, Handback::Failed);
    assert!(hub.capture().alerts.iter().any(|a| a.code == "handback-pending" && a.device_id.as_deref() == Some(ID)));
    assert!(hub.consent.forget_absent(ID, &NoLog));
    assert!(!hub.consent.recoverable(ID, true));
    hub.refresh(&store);
    let remembered = lock(&KEPT).clone().unwrap();
    assert_eq!(remembered.allowed.get(ID), Some(&false));
    assert_eq!(remembered.pending, ["other".into()].into());
    assert!(!hub.capture().alerts.iter().any(|a| a.code == "handback-pending" && a.device_id.as_deref() == Some(ID)));
    hub.consent.discover(ID, true, &NoLog);
    assert!(!hub.consent.retired(ID));
    assert!(!hub.consent.recoverable(ID, true));
}
