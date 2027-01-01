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
    firmware::{export, install_block, pairing_blocked},
};

#[derive(Default)]
struct Client {
    requests: Mutex<Vec<Request>>,
    refusal: Option<String>,
    readback: Option<&'static str>,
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
                Request::ResumeFirmware(_) => Response::Text(self.readback.unwrap_or("1.6.26").into()),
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
fn bluetooth_requires_an_explicit_choice_and_invalidates_a_stale_confirmation() {
    let (s, client) = connected(None, Arc::default());
    let d = s.data::<DevicesData>();
    let q = s.data::<QuestionData>();
    d.invoke_pairing_guide();
    d.invoke_pairing_mode("bluetooth".into());
    d.invoke_pairing_model(0, "1B6E".into());
    assert!(d.get_bt_visible() && d.get_bt_ready());
    s.act(|app| app.devices(|page, _| page.pairing.found_for_test()));
    d.invoke_bt_pair();
    assert!(!q.get_open());
    d.invoke_bt_pick("0".into());
    d.invoke_bt_pair();
    assert!(q.get_open() && q.get_text().contains("K57 RGB"));
    q.invoke_refused();
    d.invoke_bt_pair();
    assert!(q.get_open());
    // A fresh scan may put a different endpoint at the same index.
    s.act(|app| {
        app.devices(|page, _| {
            page.pairing.found_for_test();
            page.pairing.pick("0");
        })
    });
    q.invoke_accepted();
    assert!(!s.ui.with(|app| app.core.firmware.bluetooth_busy));
    assert!(s.notice().contains("selection"));
    s.service.turn_to(Case::FirmwarePaused);
    s.pass(1);
    assert!(!d.get_bt_ready() && !d.get_bt_visible());
    d.invoke_bt_pair();
    assert!(!q.get_open());
    assert!(client.requests.lock().unwrap().is_empty());
}

#[test]
fn demo_and_coolers_can_never_launch_an_updater() {
    let desk = Arc::new(DemoDesk::default());
    let s = scene_on(Pc::Full, Case::FirmwareMouse, desk.clone());
    s.act(|app| app.open_device(KATAR));
    let d = s.data::<DevicesData>();
    assert!(d.get_firmware_note().contains("predates"));
    assert!(!d.get_can_copy_firmware());
    assert!(!d.get_can_firmware());
    d.invoke_check_firmware();
    assert!(!s.data::<QuestionData>().get_open());
    s.act(|app| {
        app.core.firmware.enabled = true;
        app.open_device(HUB);
    });
    assert!(d.get_firmware_title().contains("Read only"));
    assert!(d.get_firmware_note().contains("hub"));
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
    s.service.turn_to(Case::FirmwarePaused);
    s.pass(1);
    assert!(d.get_firmware_note().contains("no update started"));
    assert!(s.ui.with(|app| export(&app.core, None).unwrap()["browserLaunchFailed"] == true));
    d.invoke_copy_firmware();
    assert!(s.notice().contains("clipboard"));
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
    assert!(d.get_firmware_note().contains("More than one"));
    state.firmware.targets.pop();
    let mouse = state.devices.iter_mut().find(|d| d.id == KATAR).unwrap();
    mouse.parent = Some("receiver".into());
    s.act(move |app| app.on_event(ServiceEvent::State(Arc::new(state))));
    assert!(!d.get_can_firmware());
    assert!(d.get_firmware_note().contains("receiver"));
    d.invoke_check_firmware();
    assert!(!s.data::<QuestionData>().get_open());
    assert!(client.requests.lock().unwrap().is_empty());
}

fn returned(s: &Scene, id: &'static str, version: &'static str) {
    s.service.turn_to(Case::FirmwareMouse);
    let mut state = (*s.service.state()).clone();
    let mouse = state.devices.iter_mut().find(|d| d.id == KATAR).unwrap();
    mouse.id = id.into();
    mouse.firmware = Some(version.into());
    state.firmware.targets = vec![FirmwareTarget { id: id.into(), version: version.into(), ..target() }];
    s.act(move |app| app.on_event(ServiceEvent::State(Arc::new(state))));
}

#[test]
fn resume_compares_the_optional_browser_version_and_a_fresh_device_reading() {
    let (s, client) = connected(None, Arc::default());
    s.service.turn_to(Case::FirmwarePaused);
    s.pass(1);
    let d = s.data::<DevicesData>();
    let q = s.data::<QuestionData>();
    d.invoke_resume_firmware();
    assert!(q.get_has_entry() && q.get_can_accept());
    for bad in ["1.05.23", "1.5.21", "1.2", "0.0.0", "PRIVATE"] {
        q.invoke_entry_edited(bad.into());
        assert!(!q.get_can_accept());
        q.invoke_accepted();
        assert!(q.get_open() && client.requests.lock().unwrap().is_empty());
    }
    q.invoke_entry_edited("1.6.26".into());
    q.invoke_accepted();
    assert!(d.get_firmware_note().contains("Waiting") && !d.get_can_copy_firmware());
    assert!(s.ui.with(|app| pairing_blocked(&app.core)));
    returned(&s, KATAR, "1.6.26");
    assert!(d.get_firmware_note().contains("both device readings agree"));
    assert!(d.get_can_copy_firmware());
    let report = s.ui.with(|app| export(&app.core, None).unwrap());
    assert_eq!(report["verification"]["before"]["observedVersion"], "1.5.22");
    assert_eq!(report["verification"]["enteredVersion"], "1.6.26");
    assert_eq!(report["verification"]["readbackVersion"], "1.6.26");
    assert_eq!(report["verification"]["recheck"], "matched");
    assert!(!report.to_string().contains("DEMO"));
    assert!(s.ui.with(|app| !pairing_blocked(&app.core)));
    s.act(|app| app.open_device(KATAR));
    assert!(d.get_can_firmware());
    returned(&s, KATAR, "1.6.25");
    assert!(!d.get_can_firmware() && d.get_firmware_note().contains("different version") && d.get_firmware_note().contains("1.6.25"));
    assert!(s.ui.with(|app| export(&app.core, None).unwrap()["verification"]["recheckVersion"] == "1.6.25"));
    d.invoke_check_firmware();
    assert!(!q.get_open());
    returned(&s, "mouse:REPLACEMENT", "1.6.26");
    d.invoke_back();
    assert!(d.get_firmware_note().contains("identity changed"));
    let changed = s.ui.with(|app| export(&app.core, None).unwrap());
    assert_eq!(changed["verification"]["recheck"], "different-device");
    assert_eq!(changed["candidates"], serde_json::json!([]));
    assert!(!changed.to_string().contains("REPLACEMENT"));
    assert_eq!(client.requests.lock().unwrap().as_slice(), [Request::ResumeFirmware(target())]);
}

#[test]
fn a_browser_mismatch_warns_after_resume_and_does_not_offer_another_update() {
    let (s, client) = connected(None, Arc::default());
    s.service.turn_to(Case::FirmwarePaused);
    s.pass(1);
    let d = s.data::<DevicesData>();
    d.invoke_resume_firmware();
    let q = s.data::<QuestionData>();
    q.invoke_entry_edited("1.10.0".into());
    q.invoke_accepted();
    assert!(s.notice().contains("resumed") && s.notice().contains("1.10.0"));
    returned(&s, KATAR, "1.6.26");
    s.act(|app| app.open_device(KATAR));
    assert!(d.get_firmware_note().contains("1.10.0") && d.get_firmware_note().contains("1.6.26"));
    assert!(!d.get_firmware_paused() && !d.get_can_firmware());
    d.invoke_check_firmware();
    assert!(!q.get_open());
    assert_eq!(client.requests.lock().unwrap().len(), 1);
    assert!(s.ui.with(|app| export(&app.core, Some(KATAR)).unwrap()["needsAttention"] == true));
    s.service.connect(false);
    s.catch_up();
    assert!(!d.get_can_copy_firmware() && !d.get_firmware_note().contains("1.10.0"));
}

#[test]
fn an_old_or_malformed_reply_never_confirms_resume() {
    let (s, _) = connected(None, Arc::default());
    s.service.turn_to(Case::FirmwarePaused);
    let d = s.data::<DevicesData>();
    for readback in ["1.5.21", "PRIVATE", "01.5.23"] {
        s.pass(1);
        s.act(move |app| app.core.parts.service = Arc::new(Client { readback: Some(readback), ..Default::default() }));
        d.invoke_resume_firmware();
        s.data::<QuestionData>().invoke_accepted();
        assert!(s.notice().contains("older or unreadable") && !s.notice().contains("PRIVATE"));
        assert!(d.get_firmware_paused() && !d.get_can_copy_firmware());
        assert!(s.ui.with(|app| install_block(&app.core).is_some()));
    }
}

#[test]
fn receiver_watch_uses_live_events_instead_of_repainting_the_cached_snapshot() {
    use nocue_core::{
        sensor::{SensorInfo, SensorKind},
        state::DeviceKind,
    };
    use std::time::Duration;

    let (s, client) = connected(None, Arc::default());
    let d = s.data::<DevicesData>();
    d.invoke_pairing_guide();
    d.invoke_pairing_model(0, "2B02".into());
    assert!(d.get_watch_visible() && d.get_watch_ready());
    let sample = |verified: Option<bool>| {
        let mut state = (*s.service.state()).clone();
        state.devices.retain(|d| !d.id.starts_with("receiver:"));
        let mut receiver = state.devices.iter().find(|d| d.id == KATAR).unwrap().clone();
        receiver.id = "receiver:PRIVATE".into();
        receiver.name = "SLIPSTREAM receiver".into();
        receiver.kind = DeviceKind::Accessory;
        receiver.parent = None;
        receiver.problem = None;
        receiver.connected = true;
        state.devices.push(receiver);
        let mut add = |part: &str, on: bool| {
            let id = format!("receiver:PRIVATE/radio.{part}");
            state.sensors.push(SensorInfo::new(&id, "PRIVATE", SensorKind::Switch));
            state.values.insert(id, f64::from(on));
        };
        add("paired", verified.is_some());
        if let Some(verified) = verified {
            add("1.2B02", true);
            add("new.1.2B02", verified);
        }
        s.act(move |app| app.on_event(ServiceEvent::State(Arc::new(state))));
    };

    d.invoke_watch_toggle();
    assert!(d.get_watch_active() && !d.get_pairing_can_copy());
    sample(None);
    crate::headless::pass(Duration::from_secs(1));
    assert!(!d.get_pairing_steps().contains("Delete"));
    sample(None);
    assert!(d.get_watch_status().contains("seconds left") && d.get_pairing_steps().contains("Delete"));
    sample(Some(false));
    assert!(d.get_watch_active() && d.get_watch_status().contains("New device"));
    sample(Some(true));
    assert!(!d.get_watch_active() && d.get_watch_status().contains("confirmed in slot 1"));
    assert!(!d.get_watch_status().contains("PRIVATE"));
    d.invoke_watch_toggle();
    sample(None);
    crate::headless::pass(Duration::from_secs(6));
    s.catch_up();
    assert!(!d.get_watch_active() && !d.get_watch_status().contains("confirmed"));
    assert!(client.requests.lock().unwrap().is_empty());
}

#[test]
fn receiver_watch_stops_on_cancel_selection_change_or_firmware_pause() {
    let (s, client) = connected(None, Arc::default());
    let d = s.data::<DevicesData>();
    d.invoke_pairing_guide();
    d.invoke_pairing_model(0, "2B10".into());
    assert!(!d.get_watch_visible());
    d.invoke_watch_toggle();
    assert!(!d.get_watch_active());
    d.invoke_pairing_model(0, "2B0F".into());
    d.invoke_watch_toggle();
    assert!(d.get_watch_active());
    d.invoke_watch_toggle();
    assert!(!d.get_watch_active() && d.get_watch_status().contains("stopped"));
    d.invoke_watch_toggle();
    d.invoke_pairing_model(0, "2B21".into());
    assert!(d.get_watch_visible() && !d.get_watch_active());
    d.invoke_watch_toggle();
    d.invoke_pairing_mode("bluetooth".into());
    assert!(!d.get_watch_visible() && !d.get_watch_active());
    d.invoke_pairing_mode("receiver".into());
    d.invoke_watch_toggle();
    assert!(d.get_watch_active());
    s.service.turn_to(Case::FirmwarePaused);
    s.pass(1);
    assert!(!d.get_watch_active() && !d.get_watch_visible());
    assert!(!d.get_pairing_steps().contains("Delete"));
    assert!(client.requests.lock().unwrap().is_empty());
}

#[test]
fn a_firmware_pause_withdraws_an_open_pairing_guide_even_on_disconnect() {
    let (s, client) = connected(None, Arc::default());
    let d = s.data::<DevicesData>();
    d.invoke_back();
    d.invoke_pairing_guide();
    d.invoke_pairing_model(0, "2B02".into());
    assert!(d.get_pairing_steps().contains("Delete") && d.get_pairing_can_copy());
    s.service.turn_to(Case::FirmwarePaused);
    s.pass(1);
    assert_eq!(d.get_pairing_heading(), "Pairing on hold");
    assert!(!d.get_pairing_steps().contains("Delete") && !d.get_pairing_can_copy());
    s.service.connect(false);
    s.catch_up();
    assert_eq!(d.get_pairing_heading(), "Pairing on hold");
    assert!(!d.get_pairing_can_copy());
    assert!(client.requests.lock().unwrap().is_empty());
}

#[test]
fn reports_use_only_public_fields_and_never_open_the_browser_or_send_commands() {
    let desk = Arc::new(DemoDesk::default());
    let (s, client) = connected(None, desk.clone());
    let d = s.data::<DevicesData>();
    d.invoke_back();
    assert!(d.get_firmware_note().contains("KATAR PRO XT") && d.get_can_copy_firmware());
    d.invoke_copy_firmware();
    assert!(s.notice().contains("Firmware report copied"));
    let report = s.ui.with(|app| export(&app.core, None).unwrap());
    assert_eq!(report["candidates"][0]["pid"], "1BAC");
    assert_eq!(report["candidates"][0]["observedVersion"], "1.5.22");
    assert!(report["candidates"][0]["updateAvailable"].is_null());
    assert!(!report.to_string().contains("DEMO"));
    let mut state = SystemState::default();
    state.firmware.paused = Some(target());
    state.firmware.problem = Some("PRIVATE".into());
    s.act(move |app| app.on_event(ServiceEvent::State(Arc::new(state))));
    let paused = s.ui.with(|app| export(&app.core, None).unwrap());
    assert!(paused["serviceProblem"] == true && paused["beforePause"]["pid"] == "1BAC");
    assert!(!paused.to_string().contains("PRIVATE") && !paused.to_string().contains("DEMO"));
    d.invoke_pairing_guide();
    d.invoke_resume_firmware();
    assert!(!s.data::<QuestionData>().get_open());
    s.service.connect(false);
    s.catch_up();
    assert!(s.ui.with(|app| pairing_blocked(&app.core) && export(&app.core, None).is_none()));
    assert_eq!(desk.firmware_visits.load(Ordering::Relaxed), 0);
    assert!(client.requests.lock().unwrap().is_empty());
}
