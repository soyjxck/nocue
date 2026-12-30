// SPDX-License-Identifier: GPL-3.0-or-later
//! The service owns the reservation. A state notification can offer recovery,
//! but only an explicit, acknowledged pause can open the vendor's page.
use std::cmp::Ordering;

use nocue_core::{
    firmware::{FirmwareTarget, kind, model, record, version},
    ipc::{Request, Response, ServiceEvent},
    state::{CoolingStatus, DeviceKind},
};
use nocue_window::{DevicesData, Page};

use crate::{
    app::{App, Core},
    shell::Question,
};

#[derive(Default)]
pub struct Firmware {
    pub enabled: bool,
    busy: bool,
    /// A service reconnect invalidates pending confirmations and replies.
    connection: u64,
    fresh: bool,
    /// Remember a reservation even when the state expires or the window closes.
    paused: Option<FirmwareTarget>,
}

impl Firmware {
    pub fn hear(&mut self, event: &ServiceEvent) {
        match event {
            ServiceEvent::Connected | ServiceEvent::Disconnected | ServiceEvent::VersionMismatch => {
                self.connection = self.connection.wrapping_add(1);
                self.fresh = false;
            }
            ServiceEvent::State(state) => {
                self.fresh = true;
                self.paused.clone_from(&state.firmware.paused);
            }
            ServiceEvent::Config(_) | ServiceEvent::Key(_) => {}
        }
    }
}

pub fn install_block(core: &Core) -> Option<&'static str> {
    let fw = &core.firmware;
    if fw.busy || fw.paused.is_some() || core.session.state().is_some_and(|s| s.firmware.problem.is_some()) {
        Some("Finish the firmware update in Devices before starting noCUE Setup.")
    } else if !fw.fresh || !core.session.can_change() || core.session.state().is_none() {
        Some("Waiting for the service to confirm that no device is paused.")
    } else {
        None
    }
}

fn target<'a>(core: &'a Core, id: &str) -> Option<&'a FirmwareTarget> {
    let state = core.session.state()?;
    let device = state.devices.iter().find(|d| d.id == id)?;
    let mut matches = state.firmware.targets.iter().filter(|t| t.id == id);
    let target = matches.next()?;
    (target.valid()
        && matches.next().is_none()
        && state.firmware.targets.iter().filter(|t| t.pid == target.pid).count() == 1
        && device.connected
        && kind(target.pid) == Some(device.kind)
        && device.parent.is_none()
        && device.problem.is_none()
        && device.cooling.is_none()
        && device.firmware.as_ref() == Some(&target.version)
        && model(target.pid) == Some(device.name.as_str()))
    .then_some(target)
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
    } else if fw.busy {
        Some("Waiting for the device…")
    } else if !fw.fresh || !core.session.can_change() || core.session.state().is_none() {
        Some("Waiting for the noCUE service.")
    } else if !resume && core.updates.starting_setup {
        Some("Finish noCUE Setup first. If you cancelled Setup, quit and reopen noCUE.")
    } else if core.session.state().is_some_and(|s| s.cooling == CoolingStatus::Blocked) {
        Some("Close iCUE first.")
    } else {
        None
    }
}

pub fn show(core: &Core, data: &DevicesData<'_>, id: Option<&str>) {
    let fw = &core.firmware;
    let problem = core.session.state().and_then(|s| s.firmware.problem.as_deref());
    let (mut title, mut note) = (String::new(), String::new());
    let mut action = false;
    if let Some(device) = &fw.paused {
        let name = model(device.pid).unwrap_or("Device");
        title = format!("{name} paused for firmware");
        note =
            format!("Firmware before the check was {}. Once Corsair has finished, close its tab and resume control here.", device.version);
        action = device.valid();
    } else if problem.is_some() {
        title = "Firmware checks unavailable".into();
    } else if let Some(device) = id.and_then(|id| target(core, id)) {
        title = "Firmware updates".into();
        note = comparison(device)
            .unwrap_or_else(|| "Check for the latest version in Corsair’s browser updater. You choose whether to install it.".into());
        action = true;
    } else if let Some(device) = id.and_then(|id| core.session.state()?.devices.iter().find(|d| d.id == id))
        && device.connected
        && device.firmware.as_ref().is_some_and(|v| !v.is_empty())
    {
        title = "Firmware  ·  Read only".into();
        note = match device.kind {
            DeviceKind::Cooler => {
                "noCUE can show this version. Firmware updates are unavailable because cooling during an update is unverified."
            }
            DeviceKind::Keyboard | DeviceKind::Mouse => {
                "The browser updater requires a supported model connected directly by USB with a unique device identity."
            }
            _ => "noCUE can show this version. Check Corsair’s support information for updates to this model.",
        }
        .into();
    }
    let reason = unavailable(core, fw.paused.is_some());
    data.set_firmware_title(title.into());
    data.set_firmware_note(note.into());
    data.set_firmware_status(problem.or(reason.filter(|_| action)).unwrap_or_default().into());
    data.set_firmware_paused(fw.paused.is_some());
    data.set_firmware_action(action);
    data.set_can_firmware(action && reason.is_none());
    data.set_can_clear_pause(action && reason.is_none() && can_clear(core));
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
    if open.shell.page != Page::Devices || open.devices.grouping || unavailable(core, action != Action::Check).is_some() {
        return None;
    }
    let firmware = &core.session.state()?.firmware;
    if action == Action::Clear && !can_clear(core) {
        return None;
    }
    if action != Action::Check {
        return firmware.paused.as_ref().filter(|t| t.valid() && Some(*t) == core.firmware.paused.as_ref());
    }
    if firmware.problem.is_some() || core.firmware.paused.is_some() || firmware.paused.is_some() {
        return None;
    }
    target(core, open.devices.opened()?)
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
            "Only continue once the check or update has ended and you’ve closed Corsair’s tab. Keep the original device connected. \
             noCUE will verify it and read its firmware before restoring control."
                .to_string(),
            "Verify and resume",
        ),
        Action::Check => (
            format!("Check {name} firmware?"),
            format!(
                "Firmware {}. Connect directly by USB and close iCUE. noCUE will pause this device’s controls and lighting. Cooling stays on.\n\n\
                 In Chrome or Edge, allow only this device and confirm any update yourself. Keep it connected until Corsair finishes.",
                device.version
            ),
            "Pause and open Corsair",
        ),
    };
    open.shell.ask(Question::new(title, text, button, move |app| {
        if connection != app.core.firmware.connection || selected(app, action) != Some(&device) {
            app.complain("The device or service changed. Check Devices and try again.");
            return;
        }
        if action == Action::Check && app.is_saving() {
            app.complain("Wait for your changes to save, then try again.");
            return;
        }
        app.core.firmware.busy = true;
        let request = match action {
            Action::Check => Request::PauseFirmware(device.clone()),
            Action::Resume => Request::ResumeFirmware(device.clone()),
            Action::Clear => Request::ClearFirmwarePause(device.clone()),
        };
        app.call(request, move |app, answer| {
            let fw = &mut app.core.firmware;
            fw.busy = false;
            if fw.connection != connection || !app.core.session.can_change() {
                app.complain("The service connection changed. Check Devices before continuing.");
                return;
            }
            // Wait for the next service snapshot before another command or Setup.
            fw.fresh = false;
            match answer {
                Ok(Response::Done) if action == Action::Check => {
                    fw.paused = Some(device);
                    if !fw.enabled || !app.open.as_ref().is_some_and(|o| o.shell.page == Page::Devices) {
                        return;
                    }
                    fw.busy = true;
                    let desk = app.core.desk.clone();
                    app.core.mail.run(
                        move || Ok(desk.open_firmware()),
                        |app, opened| {
                            app.core.firmware.busy = false;
                            if !matches!(opened, Ok(true)) {
                                app.complain("Couldn’t open Corsair. Resume control in Devices before trying again.");
                            }
                        },
                    );
                }
                Ok(Response::Done) if action == Action::Clear => {
                    fw.paused = None;
                    if let Some(open) = &mut app.open {
                        open.shell.tell(format!("Cleared the pause for {name}."), app.core.now());
                    }
                }
                Ok(Response::Text(current)) if action == Action::Resume && version(&current).is_some() => {
                    fw.paused = None;
                    if let Some(open) = &mut app.open {
                        let message = if current == device.version {
                            format!("{name} resumed. Firmware is still {current}.")
                        } else {
                            format!("{name} resumed. Firmware changed from {} to {current}.", device.version)
                        };
                        open.shell.tell(message, app.core.now());
                    }
                }
                Err(reason) | Ok(Response::Error(reason)) => app.complain(reason),
                _ => app.complain("The service didn’t confirm the change. Check Devices before trying again."),
            }
        });
    }));
}
