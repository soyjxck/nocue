// SPDX-License-Identifier: GPL-3.0-or-later
//! Setup replaces the program, or the user signs out. What was done last must not be lost, and nobody is kept waiting. How Windows asks is
//! tested in `desktop.rs`.

use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use nocue_core::{
    ipc::{Reply, Request, ServiceClient, ServiceEvent},
    option::OptionValue,
};
use nocue_window::{DevicesData, LightingData, MainWindow, Page, SettingsData, ShellData};

use crate::{
    app::{App, Clock},
    composition,
    demo::{
        DemoDesk,
        full::MOUSE,
        service::{Case, DemoService, Pc},
    },
    desktop::{Looks, local_time},
    headless,
    mail::Mail,
    now,
    runtime::Ui,
};

/// Takes its time with every change, as a real service may while the PC is busy with an update.
struct Slow {
    service: Arc<DemoService>,
    takes: Duration,
}

impl ServiceClient for Slow {
    fn listen(&self, listener: Box<dyn Fn(ServiceEvent) + Send + Sync>) {
        self.service.listen(listener);
    }

    fn call(&self, request: Request, file: Option<Vec<u8>>) -> Result<Reply, String> {
        if !matches!(request, Request::Info | Request::Config) {
            std::thread::sleep(self.takes);
        }
        self.service.call(request, file)
    }

    fn close(&self) {}
}

/// The app with its threads and in real time, on the page of a device.
fn app(takes: Duration) -> (Rc<Ui>, MainWindow, Arc<DemoService>) {
    headless::install().expect("the first window on this thread");
    let service = Arc::new(DemoService::on(Pc::Full, Case::Normal));
    let client: Arc<dyn ServiceClient> = Arc::new(Slow { service: service.clone(), takes });
    let mail = Mail::new(|| {});
    let clock = Clock { now, wall: local_time };
    let app = App::new(composition::parts(client.clone()), Arc::new(DemoDesk::default()), mail.clone(), clock, Looks::default());
    let ui = Ui::new(app);
    client.listen(Box::new(move |event| mail.post(move |app| app.on_event(event))));
    let window = ui.make_window().expect("a window in memory");
    window.global::<ShellData>().invoke_open(Page::Devices);
    window.global::<DevicesData>().invoke_open(MOUSE.into());
    let start = Instant::now();
    while !window.global::<ShellData>().get_can_change() || window.global::<DevicesData>().get_options().row_count() == 0 {
        assert!(start.elapsed() < Duration::from_secs(20), "it never gets ready");
        std::thread::sleep(Duration::from_millis(5));
        service.advance();
        ui.settle();
    }
    (ui, window, service)
}

/// How long the end takes.
fn end(ui: &Rc<Ui>) -> Duration {
    let start = Instant::now();
    ui.end();
    start.elapsed()
}

#[test]
fn settings_quit_flushes_held_controls_before_the_event_loop_stops() {
    let (ui, window, service) = app(Duration::from_millis(60));
    window.global::<DevicesData>().invoke_set_number("dpi1".into(), 900, true);
    window.global::<LightingData>().invoke_set_brightness(33);
    window.global::<SettingsData>().invoke_quit();
    assert!(ui.with(|app| app.quitting() && !app.ready_to_quit()));
    let start = Instant::now();
    while !ui.with(|app| app.ready_to_quit()) {
        assert!(start.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(5));
        ui.settle();
    }
    let config = service.config();
    assert_eq!((config.lighting.brightness, &config.devices[MOUSE].options["dpi1"]), (33, &OptionValue::Number(900)));
}

#[test]
fn tray_quit_without_a_window_has_a_deadline_even_if_the_service_is_silent() {
    let (ui, window, _) = app(Duration::from_secs(6));
    window.global::<LightingData>().invoke_set_brightness(33);
    ui.close_window();
    ui.with(|app| app.core.clock.now = || Duration::ZERO);
    ui.act(App::request_quit);
    ui.with(|app| {
        assert!(app.open.is_none() && app.quitting() && !app.ready_to_quit());
        assert_eq!(app.next_wake(), Some(crate::app::LAST_WORDS));
        app.core.clock.now = || crate::app::LAST_WORDS;
        assert!(app.is_saving() && app.ready_to_quit());
    });
}

#[test]
fn what_was_done_last_still_reaches_the_service() {
    let (ui, window, service) = app(Duration::from_millis(300));
    // The mouse is still on one slider, whose value is only sent once it lets go, and has just left another one.
    window.global::<DevicesData>().invoke_set_number("dpi1".into(), 900, true);
    window.global::<LightingData>().invoke_set_brightness(33);
    let before = service.config();
    assert!(before.lighting.brightness != 33 && !before.devices[MOUSE].options.contains_key("dpi1"), "nothing has been sent yet");
    let took = end(&ui);
    let config = service.config();
    assert_eq!((config.lighting.brightness, &config.devices[MOUSE].options["dpi1"]), (33, &OptionValue::Number(900)));
    assert!(took < Duration::from_millis(1500), "{took:?}");
}

#[test]
fn a_service_that_does_not_answer_keeps_nobody_waiting() {
    let (ui, window, _service) = app(Duration::from_secs(6));
    window.global::<LightingData>().invoke_set_brightness(33);
    let took = end(&ui);
    assert!((Duration::from_secs(1)..Duration::from_secs(3)).contains(&took), "{took:?}");
}

#[test]
fn with_nothing_to_save_it_ends_at_once() {
    let (ui, _window, _service) = app(Duration::from_secs(6));
    let took = end(&ui);
    assert!(took < Duration::from_secs(1), "{took:?}");
}
