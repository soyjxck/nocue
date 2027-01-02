// SPDX-License-Identifier: GPL-3.0-or-later
//! The service owns the reservation. A state notification can offer recovery,
//! but only an explicit, acknowledged pause can open the vendor's page.
mod readiness;
mod report;

use std::cmp::Ordering;

use nocue_core::{
    firmware::{FirmwareTarget, model, record, version},
    ipc::{Request, Response, ServiceEvent},
    state::CoolingStatus,
};
use nocue_window::{DevicesData, Page};

use readiness::{Recheck, Verification, candidates, target};

use crate::{
    app::{App, Core},
    logic::session::Link,
    shell::{Body, Question},
};

#[derive(Default)]
pub struct Firmware {
    pub enabled: bool,
    pub bluetooth_busy: bool,
    busy: bool,
    /// A service reconnect invalidates pending confirmations and replies.
    connection: u64,
    fresh: bool,
    /// Remember a reservation even when the state expires or the window closes.
    paused: Option<FirmwareTarget>,
    /// A lost reply can still leave a reservation on disk. Wait for a fresh snapshot.
    uncertain: bool,
    launch_failed: bool,
    checked: Option<Verification>,
}

impl Firmware {
    pub fn hear(&mut self, event: &ServiceEvent) {
        match event {
            ServiceEvent::Connected | ServiceEvent::Disconnected | ServiceEvent::VersionMismatch => {
                self.connection = self.connection.wrapping_add(1);
                self.fresh = false;
                self.checked = None;
                self.launch_failed = false;
            }
            ServiceEvent::State(state) => {
                self.fresh = true;
                self.uncertain = state.firmware.problem.is_some();
                if state.firmware.paused != self.paused {
                    self.launch_failed = false;
                }
                if state.firmware.paused.is_some() {
                    self.checked = None;
                }
                self.paused.clone_from(&state.firmware.paused);
            }
            ServiceEvent::Config(_) | ServiceEvent::Key(_) => {}
        }
    }
}

/// Keep the offline guide available unless a handoff is in progress or needs recovery.
pub fn pairing_blocked(core: &Core) -> bool {
    let fw = &core.firmware;
    fw.busy
        || fw.paused.is_some()
        || fw.uncertain
        || core.session.state().is_some_and(|s| s.firmware.paused.is_some() || s.firmware.problem.is_some())
}

pub fn install_block(core: &Core) -> Option<&'static str> {
    let fw = &core.firmware;
    if fw.bluetooth_busy {
        Some("Finish pairing in Windows before starting noCUE Setup.")
    } else if pairing_blocked(core) {
        Some("Finish the firmware update in Devices before starting noCUE Setup.")
    } else if matches!(core.session.link(), Link::WrongVersion | Link::Unreachable) {
        Some(
            "The service can’t confirm firmware status. Make sure no firmware update is running, then run Setup from the noCUE releases page on GitHub.",
        )
    } else if !fw.fresh || !core.session.can_change() || core.session.state().is_none() {
        Some("Waiting for the service to confirm that no device is paused.")
    } else {
        None
    }
}

pub fn bluetooth_ready(core: &Core) -> bool {
    !pairing_blocked(core) && unavailable(core, false).is_none()
}

fn comparison(target: &FirmwareTarget) -> Option<String> {
    let (listed, date) = record(target.pid)?;
    let relation = match version(&target.version)?.cmp(&version(listed)?) {
        Ordering::Less => "predates",
        Ordering::Equal => "matches",
        Ordering::Greater => "is newer than",
    };
    Some(format!("Your version {relation} {listed}, listed by LVFS on {date}. Corsair checks for current updates in your browser."))
}

fn unavailable(core: &Core, resume: bool) -> Option<&'static str> {
    let fw = &core.firmware;
    if !fw.enabled {
        Some("Firmware checks are off in the demo.")
    } else if fw.bluetooth_busy {
        Some("Finish pairing in Windows first.")
    } else if fw.busy {
        Some("Waiting for the device…")
    } else if !fw.fresh || !core.session.can_change() || core.session.state().is_none() {
        Some("Waiting for the noCUE service.")
    } else if !resume && core.updates.starting_setup {
        Some("Finish noCUE Setup first.")
    } else if core.session.state().is_some_and(|s| s.cooling == CoolingStatus::Blocked) {
        Some("Close iCUE first.")
    } else {
        None
    }
}

#[derive(Default)]
struct Panel {
    title: String,
    note: String,
    action: bool,
    report: bool,
}

fn panel(core: &Core, id: Option<&str>) -> Panel {
    let fw = &core.firmware;
    if let Some(device) = &fw.paused {
        if !device.valid() {
            return Panel {
                title: "Firmware pause needs attention".into(),
                note: "noCUE can’t identify the paused device. Keep it connected and contact Corsair.".into(),
                ..Default::default()
            };
        }
        let name = model(device.pid).unwrap_or("Device");
        let recovery = if fw.launch_failed {
            "Couldn’t open Corsair. If no update started, close any updater tabs and resume control before trying again."
        } else if can_clear(core) {
            "The device is missing. Only clear a permanent removal after the updater ends. Otherwise keep the pause."
        } else if fw.fresh && fw.uncertain {
            "Read the service message below. If the update failed or the device changed, keep it paused and contact Corsair."
        } else {
            "Keep it connected. After Corsair finishes, close its tab and resume here. If interrupted, stay paused and contact Corsair."
        };
        return Panel {
            title: format!("{name} paused for firmware"),
            note: format!("USB {:04X}  ·  Firmware was {}. {recovery}", device.pid, device.version),
            action: true,
            report: true,
        };
    }
    let state = core.session.state();
    if fw.fresh && state.is_some_and(|s| s.firmware.problem.is_some()) {
        return Panel {
            title: "Firmware checks unavailable".into(),
            note: "Let any update finish. Keep the device connected and check the service message below.".into(),
            ..Default::default()
        };
    }
    let checked = fw.checked.as_ref();
    if let Some(last) = checked
        && id.is_none_or(|id| id == last.before.id)
    {
        // After a reply, the session can still hold the snapshot from before the resume.
        let result = last.recheck(state.filter(|_| fw.fresh));
        let problem = last.unexpected() || matches!(result, Recheck::DifferentDevice | Recheck::DifferentVersion(_));
        return Panel {
            title: if problem { "Check the firmware result" } else { "Last firmware check" }.into(),
            note: last.note(result),
            action: !problem && id.is_some() && result == Recheck::Matched,
            report: true,
        };
    }
    let Some(state) = state else { return Panel::default() };
    if let Some(id) = id {
        let note = match target(state, checked, id) {
            Ok(device) => {
                let detail = comparison(device)
                    .unwrap_or_else(|| "Corsair checks for updates in your browser. You choose whether to install one.".into());
                return Panel {
                    title: "Firmware updates".into(),
                    note: format!("USB {:04X}  ·  {detail}", device.pid),
                    action: true,
                    report: true,
                };
            }
            Err("") => return Panel::default(),
            Err(reason) => reason,
        };
        return Panel { title: "Firmware  ·  Read only".into(), note: note.into(), ..Default::default() };
    }
    if unavailable(core, false).is_some() {
        return Panel::default();
    }
    let models: Vec<_> = candidates(state, checked).filter_map(|t| model(t.pid)).collect();
    let note = match models.as_slice() {
        [] => return Panel::default(),
        [name] => format!("Open {name} to check for updates in Corsair’s browser updater."),
        many => format!("Open a wired device to check with Corsair. {} devices match the USB requirements.", many.len()),
    };
    Panel { title: "Firmware updates".into(), note, report: true, action: false }
}

fn can_copy(core: &Core) -> bool {
    let fw = &core.firmware;
    fw.enabled && fw.fresh && !fw.busy && !core.updates.starting_setup && core.session.can_change() && core.session.state().is_some()
}

pub(crate) fn export(core: &Core, id: Option<&str>) -> Option<serde_json::Value> {
    let state = core.session.state()?;
    let fw = &core.firmware;
    if !can_copy(core) || state.firmware.paused != fw.paused || !panel(core, id).report {
        return None;
    }
    Some(report::project(state, id, fw.checked.as_ref(), fw.launch_failed))
}

pub fn copy_report(app: &mut App) {
    let Some(open) = &app.open else { return };
    if open.shell.page != Page::Devices || open.devices.grouping || open.devices.pairing.open {
        return;
    }
    let Some(report) = export(&app.core, open.devices.opened()) else { return };
    let desk = app.core.desk.clone();
    app.core.mail.run(
        move || Ok(desk.copy(&format!("{report:#}"))),
        |app, copied| {
            if copied != Ok(true) {
                app.complain("Couldn’t copy the firmware report. Check the clipboard and try again.");
            } else if let Some(open) = &mut app.open {
                open.shell.tell("Firmware report copied without serial numbers or USB paths.", app.core.now());
            }
        },
    );
}

pub fn show(core: &Core, data: &DevicesData, id: Option<&str>) {
    let view = panel(core, id);
    let paused = core.firmware.paused.is_some();
    let problem = core.session.state().filter(|_| core.firmware.fresh).and_then(|s| s.firmware.problem.as_deref());
    let reason = unavailable(core, paused);
    data.set_firmware_title(view.title);
    data.set_firmware_note(view.note);
    data.set_firmware_status(problem.or(reason.filter(|_| view.action)).unwrap_or_default().into());
    data.set_firmware_paused(paused);
    data.set_firmware_action(view.action);
    data.set_can_firmware(view.action && reason.is_none());
    data.set_can_copy_firmware(view.report && can_copy(core));
    data.set_can_clear_pause(view.action && reason.is_none() && can_clear(core));
}

/// Only the service can establish that the model is absent and no bootloader has appeared.
fn can_clear(core: &Core) -> bool {
    core.session.state().is_some_and(|s| s.firmware.can_clear && s.firmware.paused.is_some() && s.firmware.paused == core.firmware.paused)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Check,
    Resume,
    Clear,
}

fn selected(app: &App, action: Action) -> Option<&FirmwareTarget> {
    let core = &app.core;
    let open = app.open.as_ref()?;
    if open.shell.page != Page::Devices
        || open.devices.grouping
        || open.devices.pairing.open
        || unavailable(core, action != Action::Check).is_some()
    {
        return None;
    }
    let state = core.session.state()?;
    let firmware = &state.firmware;
    if action == Action::Clear && !can_clear(core) {
        return None;
    }
    if action != Action::Check {
        return firmware.paused.as_ref().filter(|t| t.valid() && Some(*t) == core.firmware.paused.as_ref());
    }
    if firmware.problem.is_some() || core.firmware.paused.is_some() || firmware.paused.is_some() {
        return None;
    }
    target(state, core.firmware.checked.as_ref(), open.devices.opened()?).ok()
}

pub fn ask(app: &mut App, action: Action) {
    let Some(device) = selected(app, action).cloned() else { return };
    let Some(name) = model(device.pid) else { return };
    let Some(open) = &mut app.open else { return };
    let connection = app.core.firmware.connection;
    let (title, text, button) = match action {
        Action::Clear => (
            format!("Clear the pause for {name}?"),
            "Never disconnect during an update. Clear this pause only if Corsair has finished, its tab is closed and you’ve permanently removed this device.\n\n\
             To keep using it, reconnect it after the update and choose Resume control.".into(),
            "Clear pause",
        ),
        Action::Resume => (
            format!("Resume {name}?"),
            format!(
                "Keep the original device connected. Continue only after Corsair has finished and you’ve closed its tab. \
                 If interrupted, cancel and contact Corsair.\n\nBefore the check, firmware was {}. noCUE verifies the device before resuming, \
                 then compares its version with your entry.", device.version
            ),
            "Verify and resume",
        ),
        Action::Check => (
            format!("Check {name} firmware?"),
            format!(
                "USB {:04X}  ·  Firmware {}. Connect directly, close iCUE and have a spare input device ready. noCUE pauses controls and lighting. Cooling stays on.\n\n\
                 In Chrome or Edge, allow only this device. Keep it connected and the PC awake. Note the final version before closing the tab.",
                device.pid, device.version
            ),
            "Pause and open Corsair",
        ),
    };
    let body = if action == Action::Resume {
        let before = version(&device.version);
        Body::Name {
            label: "Corsair’s final version (optional)",
            value: String::new(),
            problem: Box::new(move |value| {
                if value.is_empty() {
                    None
                } else if version(value).is_none() {
                    Some("Use three numbers like 1.2.3 or leave blank.")
                } else if version(value) < before {
                    Some("Older version. Stay paused and contact Corsair.")
                } else {
                    None
                }
            }),
        }
    } else {
        Body::Nothing
    };
    open.shell.ask_local(Question {
        title,
        text,
        accept: button,
        body,
        then: Box::new(move |app, body| {
            if connection != app.core.firmware.connection || selected(app, action) != Some(&device) {
                app.complain("The device or service changed. Check Devices and try again.");
                return;
            }
            if action == Action::Check && app.is_saving() {
                app.complain("Wait for your changes to save, then try again.");
                return;
            }
            let expected = match body {
                Body::Name { value, .. } if !value.is_empty() => Some(value),
                _ => None,
            };
            app.core.firmware.busy = true;
            let request = match action {
                Action::Check => Request::PauseFirmware(device.clone()),
                Action::Resume => Request::ResumeFirmware(device.clone()),
                Action::Clear => Request::ClearFirmwarePause(device.clone()),
            };
            app.call(request, move |app, answer| {
                let fw = &mut app.core.firmware;
                fw.busy = false;
                if fw.connection == connection || !fw.fresh {
                    fw.uncertain = true;
                    fw.fresh = false;
                }
                if fw.connection != connection || !app.core.session.can_change() {
                    app.complain("The service connection changed. Check Devices before continuing.");
                    return;
                }
                if fw.paused.as_ref().is_some_and(|p| p != &device) {
                    app.complain("The firmware pause changed. Check Devices before continuing.");
                    return;
                }
                match answer {
                    Ok(Response::Done) if action == Action::Check => open_after_pause(app, device, connection),
                    Ok(Response::Done) if action == Action::Clear => {
                        fw.paused = None;
                        fw.launch_failed = false;
                        if let Some(open) = &mut app.open {
                            open.shell.tell(format!("Cleared the pause for {name}."), app.core.now());
                        }
                    }
                    Ok(Response::Text(current)) if action == Action::Resume => {
                        if version(&current).is_none() || version(&current) < version(&device.version) {
                            app.complain("An older or unreadable firmware version came back. Check Devices and contact Corsair.");
                            return;
                        }
                        fw.paused = None;
                        fw.launch_failed = false;
                        let result = Verification { before: device, readback: current, expected };
                        if let Some(open) = &mut app.open {
                            if result.unexpected() {
                                open.shell.complain(result.message());
                            } else {
                                open.shell.tell(result.message(), app.core.now());
                            }
                        }
                        app.core.firmware.checked = Some(result);
                    }
                    Err(reason) | Ok(Response::Error(reason)) => app.complain(reason),
                    _ => app.complain("The service didn’t confirm the change. Check Devices before trying again."),
                }
            });
        }),
    });
}

fn open_after_pause(app: &mut App, device: FirmwareTarget, connection: u64) {
    let fw = &mut app.core.firmware;
    fw.checked = None;
    fw.paused = Some(device.clone());
    // The paused device can disappear from the shelf before the acknowledgement arrives.
    let still_here = app.open.as_ref().is_some_and(|o| {
        o.shell.page == Page::Devices
            && !o.devices.grouping
            && !o.devices.pairing.open
            && o.devices.opened().is_none_or(|id| id == device.id)
    });
    fw.launch_failed = !fw.enabled || !still_here;
    if fw.launch_failed {
        return;
    }
    fw.busy = true;
    let desk = app.core.desk.clone();
    app.core.mail.run(
        move || Ok(desk.open_firmware()),
        move |app, opened| {
            let fw = &mut app.core.firmware;
            fw.busy = false;
            if fw.connection == connection && fw.paused.as_ref() == Some(&device) && !matches!(opened, Ok(true)) {
                fw.launch_failed = true;
                app.complain("Couldn’t open Corsair. Resume control in Devices before trying again.");
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::service::Case;

    #[test]
    fn an_incompatible_service_keeps_setup_blocked_and_explains_manual_recovery() {
        let scene = crate::tests::scene(Case::WrongVersion);
        scene.pass(10);
        scene.ui.with(|app| {
            let reason = install_block(&app.core).unwrap();
            assert!(reason.contains("no firmware update is running") && reason.contains("releases page"));
        });
    }

    #[test]
    fn a_service_timeout_replaces_the_transient_wait_message() {
        let scene = crate::tests::scene(Case::NoService);
        assert!(scene.ui.with(|app| install_block(&app.core).unwrap().contains("Waiting")));
        scene.pass(10);
        assert!(scene.ui.with(|app| install_block(&app.core).unwrap().contains("releases page")));
    }
}
