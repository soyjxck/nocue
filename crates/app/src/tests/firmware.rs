// SPDX-License-Identifier: GPL-3.0-or-later
//! Real callbacks, a simulated service and a desk that counts browser requests.
use std::sync::{Arc, Mutex, atomic::Ordering};

use nocue_core::{
    firmware::FirmwareTarget,
    ipc::{Reply, Request, Response, ServiceClient, ServiceEvent},
    state::SystemState,
};
use nocue_window::{DevicesData, Page, QuestionData};

use super::scene_on;
use crate::{
    demo::{
        DemoDesk,
        full::{HUB, KATAR},
        render::Scene,
        service::{Case, Pc},
    },
    firmware::install_block,
};

#[derive(Default)]
struct Client {
    requests: Mutex<Vec<Request>>,
    refusal: Option<String>,
}

impl ServiceClient for Client {
    fn listen(&self, _: Box<dyn Fn(ServiceEvent) + Send + Sync>) {}
    fn close(&self) {}
    fn call(&self, request: Request, file: Option<Vec<u8>>) -> Result<Reply, String> {
        assert!(file.is_none());
        self.requests.lock().unwrap().push(request.clone());
        if let Some(why) = &self.refusal {
            return Err(why.clone());
        }
        Ok((
            match request {
                Request::PauseFirmware(_) | Request::ClearFirmwarePause(_) => Response::Done,
                Request::ResumeFirmware(_) => Response::Text("1.6.26".into()),
                _ => return Err("Unexpected command".into()),
            },
            None,
        ))
    }
}

fn connected(refusal: Option<String>, desk: Arc<DemoDesk>) -> (Scene, Arc<Client>) {
    let s = scene_on(Pc::Full, Case::FirmwareMouse, desk);
    let client = Arc::new(Client { refusal, ..Default::default() });
    let worker = client.clone();
    s.act(move |app| {
        app.core.parts.service = worker;
        app.core.firmware.enabled = true;
        app.open_device(KATAR);
    });
    (s, client)
}

fn target() -> FirmwareTarget {
    FirmwareTarget { id: KATAR.into(), pid: 0x1BAC, version: "1.5.22".into() }
}

#[test]
fn demo_and_coolers_can_never_launch_an_updater() {
    let desk = Arc::new(DemoDesk::default());
    let s = scene_on(Pc::Full, Case::FirmwareMouse, desk.clone());
    s.act(|app| app.open_device(KATAR));
    let d = s.data::<DevicesData>();
    assert!(d.get_firmware_note().contains("predates"));
    assert!(!d.get_can_firmware());
    d.invoke_check_firmware();
    assert!(!s.data::<QuestionData>().get_open());
    s.act(|app| {
        app.core.firmware.enabled = true;
        app.open_device(HUB);
    });
    assert!(d.get_firmware_title().contains("Read only"));
    assert!(!d.get_firmware_action());
    d.invoke_check_firmware();
    assert!(!s.data::<QuestionData>().get_open());
    assert_eq!(desk.firmware_visits.load(Ordering::Relaxed), 0);
    assert!(s.service.take_asked().is_empty());
}

#[test]
fn only_a_successful_confirmed_pause_opens_the_page_and_resume_shows_readback() {
    let desk = Arc::new(DemoDesk::default());
    let (s, client) = connected(None, desk.clone());
    let d = s.data::<DevicesData>();
    let q = s.data::<QuestionData>();
    assert!(d.get_can_firmware() && d.get_facts().contains("Firmware 1.5.22"));
    assert_eq!(d.get_firmware_title(), "Firmware updates");
    assert!(s.ui.with(|app| install_block(&app.core).is_none()));
    d.invoke_check_firmware();
    assert!(q.get_title().contains("KATAR PRO XT"));
    assert!(q.get_text().contains("USB") && q.get_text().contains("iCUE"));
    q.invoke_refused();
    assert!(client.requests.lock().unwrap().is_empty());
    assert_eq!(desk.firmware_visits.load(Ordering::Relaxed), 0);
    d.invoke_check_firmware();
    q.invoke_accepted();
    assert_eq!(desk.firmware_visits.load(Ordering::Relaxed), 1);
    assert!(s.ui.with(|app| install_block(&app.core).is_some()));
    assert!(d.get_firmware_paused());
    assert!(!d.get_can_firmware(), "wait for fresh state");
    s.service.turn_to(Case::FirmwarePaused);
    s.pass(1);
    assert!(d.get_can_firmware() && d.get_firmware_paused());
    d.invoke_resume_firmware();
    assert!(q.get_text().contains("closed"));
    q.invoke_accepted();
    assert!(s.notice().contains("1.5.22") && s.notice().contains("1.6.26"), "{}", s.notice());
    assert_eq!(client.requests.lock().unwrap().as_slice(), [Request::PauseFirmware(target()), Request::ResumeFirmware(target())]);
    assert_eq!(desk.firmware_visits.load(Ordering::Relaxed), 1);
    s.service.turn_to(Case::Normal);
    s.pass(1);
    assert!(s.ui.with(|app| install_block(&app.core).is_none()));
}

#[test]
fn lost_device_or_setup_during_confirmation_cancels_the_handoff() {
    let desk = Arc::new(DemoDesk::default());
    let (s, client) = connected(None, desk.clone());
    let d = s.data::<DevicesData>();
    let q = s.data::<QuestionData>();
    d.invoke_check_firmware();
    s.act(|app| app.core.updates.starting_setup = true);
    q.invoke_accepted();
    assert!(!d.get_can_firmware());
    s.act(|app| app.core.updates.starting_setup = false);
    d.invoke_check_firmware();
    s.service.turn_to(Case::Normal);
    s.pass(1);
    q.invoke_accepted();
    assert!(client.requests.lock().unwrap().is_empty());
    assert_eq!(desk.firmware_visits.load(Ordering::Relaxed), 0);
}

#[test]
fn paused_mouse_survives_an_empty_device_list_and_a_disconnect_without_reopening_the_browser() {
    let desk = Arc::new(DemoDesk::default());
    let (s, client) = connected(Some("Mouse still in bootloader".into()), desk.clone());
    s.open(Page::Devices);
    s.act(|app| {
        let mut state = SystemState::default();
        state.firmware.paused = Some(target());
        state.firmware.problem = Some("Reconnect the original mouse.".into());
        app.on_event(ServiceEvent::State(Arc::new(state)));
    });
    let d = s.data::<DevicesData>();
    assert!(!d.get_is_open() && d.get_nothing().is_empty());
    assert!(d.get_can_firmware() && d.get_firmware_paused());
    assert!(d.get_firmware_status().contains("Reconnect"));
    d.invoke_resume_firmware();
    s.data::<QuestionData>().invoke_accepted();
    assert_eq!(s.notice(), "Mouse still in bootloader");
    assert!(d.get_firmware_paused());
    s.service.connect(false);
    s.catch_up();
    assert!(!d.get_can_firmware());
    assert!(s.ui.with(|app| install_block(&app.core).is_some()));
    assert_eq!(client.requests.lock().unwrap().as_slice(), [Request::ResumeFirmware(target())]);
    assert_eq!(desk.firmware_visits.load(Ordering::Relaxed), 0);
}

#[test]
fn refusing_the_pause_keeps_the_browser_closed() {
    let desk = Arc::new(DemoDesk::default());
    let (s, _) = connected(Some("Still in use".into()), desk.clone());
    s.data::<DevicesData>().invoke_check_firmware();
    s.data::<QuestionData>().invoke_accepted();
    assert_eq!(s.notice(), "Still in use");
    assert_eq!(desk.firmware_visits.load(Ordering::Relaxed), 0);
}

#[test]
fn failed_browser_launch_leaves_a_visible_reservation() {
    let (s, _) = connected(None, Arc::new(DemoDesk { refuses: true, ..Default::default() }));
    let d = s.data::<DevicesData>();
    d.invoke_check_firmware();
    s.data::<QuestionData>().invoke_accepted();
    assert!(s.notice().contains("Resume control") && d.get_firmware_paused());
    assert!(s.ui.with(|app| install_block(&app.core).is_some()));
}

#[test]
fn a_wired_k70_max_uses_the_browser_without_claiming_a_catalogue_version() {
    let desk = Arc::new(DemoDesk::default());
    let (s, client) = connected(None, desk.clone());
    let keyboard = FirmwareTarget { id: "keyboard:DEMO-MAX".into(), pid: 0x1BC0, version: "1.2.3".into() };
    let mut state = (*s.service.state()).clone();
    let keys = state.devices.iter_mut().find(|d| d.kind == nocue_core::state::DeviceKind::Keyboard).unwrap();
    keys.id.clone_from(&keyboard.id);
    keys.name = "K70 MAX".into();
    keys.firmware = Some(keyboard.version.clone());
    let id = keyboard.id.clone();
    state.firmware.targets.push(keyboard.clone());
    s.act(move |app| {
        app.on_event(ServiceEvent::State(Arc::new(state)));
        app.open_device(&id);
    });
    let d = s.data::<DevicesData>();
    assert!(d.get_can_firmware());
    assert!(d.get_firmware_note().contains("browser") && !d.get_firmware_note().contains("LVFS"));
    d.invoke_check_firmware();
    let q = s.data::<QuestionData>();
    assert!(q.get_title().contains("K70 MAX"));
    q.invoke_accepted();
    assert_eq!(desk.firmware_visits.load(Ordering::Relaxed), 1);
    assert_eq!(client.requests.lock().unwrap().as_slice(), [Request::PauseFirmware(keyboard)]);
}

#[test]
fn clearing_requires_fresh_service_permission_and_a_separate_confirmation() {
    let desk = Arc::new(DemoDesk::default());
    let (s, client) = connected(None, desk.clone());
    s.service.turn_to(Case::FirmwarePaused);
    s.pass(1);
    let d = s.data::<DevicesData>();
    let q = s.data::<QuestionData>();
    assert!(d.get_firmware_paused() && !d.get_can_clear_pause());
    d.invoke_clear_pause();
    assert!(!q.get_open());
    let mut state = (*s.service.state()).clone();
    state.firmware.can_clear = true;
    let allow = || {
        let allowed = Arc::new(state.clone());
        s.act(move |app| app.on_event(ServiceEvent::State(allowed)));
        assert!(d.get_can_clear_pause());
        d.invoke_clear_pause();
        assert!(q.get_text().contains("permanently removed") && q.get_text().contains("Never disconnect"));
    };
    allow();
    s.pass(1);
    q.invoke_accepted();
    assert!(client.requests.lock().unwrap().is_empty());
    allow();
    q.invoke_accepted();
    assert_eq!(client.requests.lock().unwrap().as_slice(), [Request::ClearFirmwarePause(target())]);
    assert_eq!(desk.firmware_visits.load(Ordering::Relaxed), 0);
    assert!(!d.get_firmware_paused());
}

#[test]
fn ambiguous_or_wireless_devices_cannot_be_selected() {
    let (s, client) = connected(None, Arc::default());
    let d = s.data::<DevicesData>();
    let mut state = (*s.service.state()).clone();
    state.firmware.targets.push(target());
    let duplicate = Arc::new(state.clone());
    s.act(move |app| app.on_event(ServiceEvent::State(duplicate)));
    assert!(!d.get_can_firmware());
    state.firmware.targets.pop();
    let mouse = state.devices.iter_mut().find(|d| d.id == KATAR).unwrap();
    mouse.parent = Some("receiver".into());
    s.act(move |app| app.on_event(ServiceEvent::State(Arc::new(state))));
    assert!(!d.get_can_firmware());
    d.invoke_check_firmware();
    assert!(!s.data::<QuestionData>().get_open());
    assert!(client.requests.lock().unwrap().is_empty());
}
