// SPDX-License-Identifier: GPL-3.0-or-later
//! From a report of the service to what Windows is told, and back from a click. When to say something is tested in `logic/alarms.rs`.

use std::{
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

use nocue_window::{HomeData, Mood, Page, SettingsData, ShellData};

use super::{scene, scene_with};
use crate::{
    app::App,
    demo::{DemoDesk, render::Scene, service::Case},
    headless,
    logic::{
        advice::{self, Notifications},
        alarms::Order,
    },
    mail::Mail,
    parts::Desk,
    runtime,
};

/// The app, and what it told Windows.
fn listen(case: Case) -> (Scene, Arc<DemoDesk>) {
    let desk = Arc::new(DemoDesk::default());
    (scene_with(case, desk.clone()), desk)
}

fn told(desk: &DemoDesk) -> Vec<Order> {
    std::mem::take(&mut desk.told.lock().expect("nobody panics here"))
}

#[test]
fn a_report_delayed_by_the_window_is_not_a_fresh_reading() {
    let (s, _) = listen(Case::Normal);
    let state = s.service.state();
    s.act(move |app| {
        let received = app.core.now().saturating_sub(Duration::from_secs(5));
        app.on_event_at(nocue_core::ipc::ServiceEvent::State(state), received);
    });
    assert!(s.ui.with(|app| app.core.session.state().is_none()));
    s.pass(1);
    assert!(s.ui.with(|app| app.core.session.state().is_some()));
}

#[test]
fn windows_says_the_same_as_the_window() {
    let (s, desk) = listen(Case::Normal);
    s.pass(10);
    assert_eq!(told(&desk), []);
    s.service.turn_to(Case::PumpStopped);
    s.pass(60);
    let orders = told(&desk);
    let [Order::Show(message)] = orders.as_slice() else { panic!("{orders:?}") };
    let window = s.data::<HomeData>().get_status();
    assert_eq!((message.title.as_str(), message.text.as_str()), (window.title.as_str(), window.text.as_str()));
    assert!(message.text.contains("shut the PC down"));

    s.service.turn_to(Case::Normal);
    s.pass(61);
    let orders = told(&desk);
    let [Order::Replace(message)] = orders.as_slice() else { panic!("{orders:?}") };
    assert_eq!(message.title, "The pump is running again");
}

/// Critical like a pump that has stopped, but in words of its own.
#[test]
fn windows_also_says_that_a_pump_is_silent() {
    let (s, desk) = listen(Case::PumpSilent);
    s.pass(10);
    let orders = told(&desk);
    let [Order::Show(message)] = orders.as_slice() else { panic!("{orders:?}") };
    assert_eq!((message.title.as_str(), message.mood), ("The pump's speed is unknown", advice::Mood::Critical));
    s.service.turn_to(Case::Normal);
    s.pass(61);
    let orders = told(&desk);
    let [Order::Replace(message)] = orders.as_slice() else { panic!("{orders:?}") };
    assert_eq!(message.title, "The pump's speed is known again");
}

#[test]
fn it_works_without_a_window_too() {
    let (s, desk) = listen(Case::Normal);
    s.act(|app| app.open = None);
    s.service.turn_to(Case::TooHot);
    s.pass(10);
    assert!(matches!(told(&desk).as_slice(), [Order::Show(message)] if message.code == "coolant-critical"));
}

#[test]
fn whoever_has_the_window_in_front_sees_it_there_on_every_page() {
    let (s, desk) = listen(Case::Normal);
    s.act(|app| app.is_watched = true);
    s.open(Page::Settings);
    let shell = s.data::<ShellData>();
    assert!(!shell.get_has_banner());
    s.service.turn_to(Case::PumpStopped);
    s.pass(10);
    assert_eq!(told(&desk), []);
    assert!(shell.get_has_banner());
    let banner = shell.get_banner();
    assert_eq!((banner.title.as_str(), banner.mood), ("The pump may have stopped", Mood::Critical));
    // Closed or not: they know.
    s.act(|app| app.open = None);
    s.pass(60);
    assert_eq!(told(&desk), []);
}

/// It is remembered that the window was in front, but not once it is gone.
#[test]
fn a_window_that_is_closed_is_not_in_front() {
    let (s, desk) = listen(Case::Normal);
    s.act(|app| app.is_watched = true);
    s.act(|app| app.open = None);
    s.service.turn_to(Case::PumpStopped);
    s.pass(10);
    assert!(matches!(told(&desk).as_slice(), [Order::Show(_)]));
}

#[test]
fn a_service_that_is_gone_is_said_as_well() {
    let (s, desk) = listen(Case::Normal);
    s.service.connect(false);
    s.wait(29_000);
    assert_eq!(told(&desk), []);
    s.wait(3_000);
    let orders = told(&desk);
    let [Order::Show(message)] = orders.as_slice() else { panic!("{orders:?}") };
    assert_eq!(message.title, "The noCUE service isn't answering");
    s.wait(60_000);
    assert_eq!(told(&desk), []);
    s.service.connect(true);
    s.pass(61);
    assert!(matches!(told(&desk).as_slice(), [Order::Remove(_)]));
}

#[test]
fn a_click_opens_the_page_where_something_can_be_done() {
    let s = scene(Case::Failsafe);
    runtime::follow("cooling".into());
    s.catch_up();
    assert_eq!(s.data::<ShellData>().get_page(), Page::Cooling);
    // Above it stands what is wrong.
    assert_eq!(s.data::<ShellData>().get_banner().title, "Everything is at full speed, to be safe");
    runtime::follow("https://example.com".into());
    s.catch_up();
    assert_eq!(s.data::<ShellData>().get_page(), Page::Home, "anything else only opens the window");
}

/// Presses the button, and returns what Windows was told and what the line below it says. On a thread of its own, because each has room
/// for one window.
fn try_out(desk: DemoDesk) -> (Vec<Order>, String) {
    let press = move || {
        let desk = Arc::new(desk);
        let s = scene_with(Case::Normal, desk.clone());
        // It is right in front of the user, and yet it shows one.
        s.act(|app| app.is_watched = true);
        s.open(Page::Settings);
        let settings = s.data::<SettingsData>();
        assert_eq!((settings.get_test_result().as_str(), settings.get_can_test()), ("", true));
        settings.invoke_test_warning();
        s.catch_up();
        assert!(settings.get_can_test(), "it can be tried again");
        (told(&desk), settings.get_test_result())
    };
    std::thread::spawn(press).join().expect("nobody panics here")
}

#[test]
fn a_test_goes_out_like_a_real_warning_and_says_what_became_of_it() {
    for outcome in Notifications::ALL {
        let (orders, line) = try_out(DemoDesk { notifications: outcome, ..Default::default() });
        let [Order::Show(message)] = orders.as_slice() else { panic!("{orders:?}") };
        assert_eq!(*message, advice::test());
        assert_eq!(line, outcome.about_test());
    }
    // It isn't turned off, but Windows says no.
    assert_eq!(try_out(DemoDesk { refuses: true, ..Default::default() }).1, Notifications::Refused.about_test());
    // It is, and that says more.
    let desk = DemoDesk { refuses: true, notifications: Notifications::OffForApp, ..Default::default() };
    assert_eq!(try_out(desk).1, Notifications::OffForApp.about_test());
}

#[test]
fn a_click_on_the_test_says_that_it_came_back() {
    let (s, desk) = listen(Case::Normal);
    s.open(Page::Settings);
    let settings = s.data::<SettingsData>();
    settings.invoke_test_warning();
    s.open(Page::Lighting);
    runtime::follow(advice::TEST.into());
    s.catch_up();
    assert_eq!(s.data::<ShellData>().get_page(), Page::Settings);
    assert!(settings.get_test_result().contains("Your click led back here"));
    // Nothing takes that back, and the next test starts anew.
    s.pass(5);
    assert!(settings.get_test_result().contains("Your click led back here"));
    settings.invoke_test_warning();
    s.catch_up();
    assert_eq!(settings.get_test_result(), Notifications::On.about_test());
    assert_eq!(told(&desk).len(), 2);
}

/// Windows takes as long as it likes. Nothing overtakes, and the app goes on.
#[test]
fn one_thing_is_said_after_the_other() {
    struct Slow {
        started: Sender<Order>,
        may_end: Mutex<Receiver<()>>,
    }
    impl Desk for Slow {
        fn starts_with_windows(&self) -> bool {
            false
        }
        fn set_starts_with_windows(&self, _: bool) -> bool {
            false
        }
        fn choose_pictures(&self, _: Option<crate::desktop::WindowId>) -> Result<Vec<std::path::PathBuf>, String> {
            Ok(Vec::new())
        }
        fn copy(&self, _: &str) -> bool {
            false
        }
        fn open_licence(&self) -> bool {
            false
        }
        fn notify(&self, order: &Order) -> bool {
            let _ = self.started.send(order.clone());
            self.may_end.lock().expect("nobody panics here").recv().is_ok()
        }
        fn notifications(&self) -> Notifications {
            Notifications::On
        }
    }

    let s = scene(Case::Normal);
    let (started, has_started) = channel();
    let (end, may_end) = channel();
    let (mail, wake) = channel();
    let desk = Slow { started, may_end: Mutex::new(may_end) };
    s.act(move |app| {
        app.core.desk = Arc::new(desk);
        let wake = Mutex::new(mail);
        app.core.mail = Mail::new(move || {
            let _ = wake.lock().expect("nobody panics here").send(());
        });
    });
    // The service of the scene still posts to the old mail, so here the reports come in by hand.
    let report = |case: Case, seconds: usize| {
        s.service.turn_to(case);
        for _ in 0..seconds {
            headless::pass(Duration::from_secs(1));
            let state = s.service.state();
            s.ui.act(move |app: &mut App| app.on_event(nocue_core::ipc::ServiceEvent::State(state)));
        }
    };
    let long = Duration::from_secs(20);
    report(Case::PumpStopped, 10);
    let next = || has_started.recv_timeout(long).expect("something is said");
    assert!(matches!(next(), Order::Show(_)));
    report(Case::Normal, 70);
    report(Case::PumpStopped, 10);
    // A test has to wait like everything else, and meanwhile there is no second one.
    s.open(Page::Settings);
    let settings = s.data::<SettingsData>();
    settings.invoke_test_warning();
    settings.invoke_test_warning();
    s.catch_up();
    assert_eq!((settings.get_test_result().as_str(), settings.get_can_test()), ("Asking Windows…", false));
    assert!(has_started.try_recv().is_err(), "Windows is still busy");
    end.send(()).expect("it waits");
    wake.recv_timeout(long).expect("it says when it is done");
    s.ui.settle();
    assert!(matches!(next(), Order::Replace(_)));
    end.send(()).expect("it waits");
    assert!(matches!(next(), Order::Show(message) if message.code == "pump-stopped"));
    end.send(()).expect("it waits");
    assert!(matches!(next(), Order::Show(message) if message.code == advice::TEST));
    end.send(()).expect("it waits");
    wake.recv_timeout(long).expect("it says when it is done");
    s.ui.settle();
    assert_eq!(settings.get_test_result(), Notifications::On.about_test());
    assert!(has_started.try_recv().is_err(), "that was all");
}
