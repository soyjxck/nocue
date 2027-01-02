// SPDX-License-Identifier: GPL-3.0-or-later
//! A missing device may have only a light or a fan rule. A missing cooler may still need a handback
//! even if the owner has never saved any settings for it.

use std::collections::BTreeMap;

use nocue_core::{
    config::DeviceConfig,
    ipc::{Request, Response},
    state::CoolingStatus,
};
use nocue_window::{DeviceLook, DeviceRow, Page};

use super::DevicesPage;
use crate::{
    app::{App, Cx},
    logic::{
        origin,
        session::{Pace, Session},
    },
    shell::Question,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Missing {
    Device,
    Cooler,
    Pending,
}

fn owner(key: &str) -> &str {
    key.split_once('/').map_or(key, |(id, _)| id)
}

pub(super) fn list(session: &Session) -> BTreeMap<&str, Missing> {
    let mut ids = BTreeMap::new();
    let Some(hardware) = session.hardware() else { return ids };
    let lights = session.usual_lighting().into_iter().chain(session.scenes().iter().filter_map(|scene| scene.lighting.as_ref()));
    for key in lights.flat_map(|lighting| lighting.zone_overrides.keys()) {
        ids.insert(owner(key), Missing::Device);
    }
    for id in session.usual_screens().chain(session.scenes().iter().flat_map(|scene| scene.screens.keys().chain(scene.options.keys()))) {
        ids.insert(id.as_str(), Missing::Device);
    }
    for profile in session.cooling().into_iter().flat_map(|c| &c.profiles) {
        // A number alone is the old rule for that fan on every controller.
        for key in profile.overrides.keys().filter(|key| key.parse::<u8>().is_err()) {
            ids.insert(owner(key), Missing::Cooler);
        }
    }
    for group in session.groups() {
        for id in group.radiator_of.iter().chain(&group.fans) {
            ids.insert(owner(id), Missing::Cooler);
        }
    }
    for (id, config) in session.devices().into_iter().flatten() {
        // A refusal on its own is deliberately kept and offers nothing to delete.
        let has_settings = config.name.is_some() || !config.parts.is_empty() || !config.options.is_empty() || ids.contains_key(id.as_str());
        match config.control {
            Some(false) if !has_settings => {}
            Some(_) => {
                ids.insert(id, Missing::Cooler);
            }
            None => {
                ids.entry(id).or_insert(Missing::Device);
            }
        }
    }
    for device in &hardware.devices {
        ids.remove(device.id.as_str());
    }
    // A tested cooler may have only a name or lights, without an explicit control decision.
    for (id, kind) in &mut ids {
        if matches!(id.split_once(':'), Some(("commander-core" | "commander-pro" | "link-hub" | "hydro-platinum", _))) {
            *kind = Missing::Cooler;
        }
    }
    for alert in hardware.alerts.iter().filter(|alert| alert.code == "handback-pending") {
        if let Some(id) = alert.device_id.as_deref()
            && !id.is_empty()
            && !hardware.devices.iter().any(|device| device.id == id && device.connected)
        {
            ids.insert(id, Missing::Pending);
        }
    }
    ids
}

impl Missing {
    pub(super) fn look(self) -> DeviceLook {
        if self == Self::Device { DeviceLook::Other } else { DeviceLook::Cooler }
    }

    pub(super) fn facts(self, id: &str) -> String {
        match self {
            Self::Pending => format!("{id} · Check the cooler's connection. Choose “Forget it” only if you removed it from this PC."),
            _ => format!(
                "{id} · Not here now. Choose “Forget it” to remove its saved lights, speeds, screens and other settings, including those in scenes."
            ),
        }
    }

    pub(super) fn row(self, session: &Session, id: &str) -> DeviceRow {
        let name = session.names().device(id);
        let pending = self == Self::Pending;
        let detail = if pending { "Missing cooler. Check its connection." } else { "Not here now. Its settings wait for it." };
        DeviceRow {
            id: id.into(),
            spoken: format!("{name}, {detail}"),
            name,
            detail: detail.into(),
            look: self.look(),
            is_absent: true,
            needs_attention: pending,
            ..Default::default()
        }
    }
}

fn current(session: &Session, id: &str) -> Option<Missing> {
    if !session.can_change() || session.state()?.cooling == CoolingStatus::Blocked {
        return None;
    }
    list(session).get(id).copied()
}

impl DevicesPage {
    pub fn forget(&mut self, cx: &mut Cx<'_>) {
        let Some(id) = self.open.clone() else { return };
        let session = &cx.core.session;
        let Some(kind) = current(session, &id) else {
            cx.shell.complain("Check the device list again before forgetting this device.");
            return;
        };
        let name = session.names().device(&id);
        let connection = session.connection();
        let (title, text, accept) = match kind {
            Missing::Device => return self.clear_settings(cx, &id),
            Missing::Cooler => (
                format!("Forget the settings for {name}?"),
                format!(
                    "{id} · This removes its settings and takes its fans out of groups. If you told noCUE to leave it alone, that choice stays."
                ),
                "Forget settings",
            ),
            Missing::Pending => (
                format!("Have you removed {name} from this PC?"),
                format!(
                    "{id} · A loose USB cable can leave the fans at their last speed. If the cooler is still installed, cancel and check the connection.\n\nConfirm only if you physically removed it. noCUE will stop trying to return control to this cooler. Its settings stay saved."
                ),
                "I removed this cooler",
            ),
        };
        cx.shell.ask(Question::new(title, text, accept, move |app| {
            let shown = app.open.as_ref().filter(|open| open.shell.page == Page::Devices).and_then(|open| open.devices.opened());
            if shown != Some(&id) || app.core.session.connection() != connection || current(&app.core.session, &id) != Some(kind) {
                app.complain("The device list changed. Check the cooler again.");
                return;
            }
            if kind == Missing::Pending {
                confirm_removal(app, id, connection);
            } else {
                app.devices(|page, cx| page.clear_settings(cx, &id));
            }
        }));
    }

    fn clear_settings(&mut self, cx: &mut Cx<'_>, id: &str) {
        self.held = None;
        self.back(cx);
        let now = cx.now();
        let session = &mut cx.core.session;
        session.change_device(id, Pace::Click, now, |config| {
            *config = DeviceConfig { control: config.control.filter(|may| !may), ..Default::default() };
        });
        let keep = |key: &str| !origin::belongs_to(key, id);
        session.change_usual_lighting(Pace::Click, now, |lights| lights.zone_overrides.retain(|key, _| keep(key)));
        session.forget_usual_screen(id, now);
        session.change_groups(Pace::Click, now, |groups| {
            for group in groups {
                group.fans.retain(|key| keep(key));
                if group.radiator_of.as_deref() == Some(id) {
                    group.radiator_of = None;
                }
            }
        });
        session.change_cooling(Pace::Click, now, |cooling| {
            for profile in &mut cooling.profiles {
                profile.overrides.retain(|key, _| key.parse::<u8>().is_ok() || keep(key));
                profile.of_groups.retain(|key, _| keep(key));
            }
        });
        session.change_scenes(Pace::Click, now, |scenes| {
            for scene in scenes {
                if let Some(lights) = &mut scene.lighting {
                    lights.zone_overrides.retain(|key, _| keep(key));
                }
                scene.screens.remove(id);
                scene.options.remove(id);
            }
        });
    }
}

/// This acknowledgement is separate from settings and cannot be undone through the settings history.
fn confirm_removal(app: &mut App, id: String, connection: u64) {
    app.call(Request::ForgetAbsent(id.clone()), move |app, answer| {
        if app.core.session.connection() != connection {
            return;
        }
        match answer {
            Ok(Response::Done) => app.devices(|page, cx| {
                if page.opened() == Some(&id) {
                    page.back(cx);
                }
                cx.shell.tell("noCUE will stop trying to return control to this cooler. Its settings are unchanged.", cx.now());
            }),
            Err(reason) | Ok(Response::Error(reason)) => app.complain(format!("Couldn't confirm the cooler's removal. {reason}")),
            Ok(_) => app.complain("The service did not confirm the cooler's removal. Check the device list again."),
        }
    });
}
