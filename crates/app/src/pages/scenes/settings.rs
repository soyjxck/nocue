// SPDX-License-Identifier: GPL-3.0-or-later
//! Device settings that only apply while a scene is on.
use std::collections::BTreeMap;

use nocue_core::{
    option::{DeviceOption, OptionKind, OptionValue},
    scene::{Scene, scene_option},
};
use nocue_window::{Choice, MainWindow, Number, OptionLook, OptionRow, SceneData};
use slint::ComponentHandle;

use super::{Cx, Pace, Rows, ScenesPage, Session, choice};

#[derive(Default)]
pub(super) struct SceneSettings {
    available: Rows<Choice>,
    selected: Rows<OptionRow>,
    lists: BTreeMap<String, Rows<Choice>>,
}

// Neither device ids nor option ids may contain a slash.
fn current<'a>(session: &'a Session, device: &str, id: &str) -> Option<&'a DeviceOption> {
    let live = session.state()?.devices.iter().find(|d| d.id == device)?;
    scene_option(live, id)
}

impl ScenesPage {
    pub fn edit_option(&mut self, cx: &mut Cx<'_>, key: &str, edit: Option<OptionValue>) {
        let Some((device, id)) = key.split_once('/') else { return };
        let session = &cx.core.session;
        let Some(scene) = self.opened(session) else { return };
        let Some(option) = current(session, device, id) else { return };
        let selected = scene.options.get(device).is_some_and(|options| options.contains_key(id));
        if selected != edit.is_some() {
            return;
        }
        let value = edit.unwrap_or_else(|| option.value.clone());
        if option.kind.fits(&value) {
            self.change(cx, Pace::Click, |scene| {
                scene.options.entry(device.into()).or_default().insert(id.into(), value);
            });
        }
    }

    pub fn remove_option(&mut self, cx: &mut Cx<'_>, key: &str) {
        let Some((device, id)) = key.split_once('/') else { return };
        self.change(cx, Pace::Click, |scene| {
            if let Some(options) = scene.options.get_mut(device) {
                options.remove(id);
                if options.is_empty() {
                    scene.options.remove(device);
                }
            }
        });
    }
}

impl SceneSettings {
    pub(super) fn show(&mut self, session: &Session, scene: &Scene, window: &MainWindow) {
        let data = window.global::<SceneData>();
        let names = session.names();
        let mut available = vec![choice("", "Add a device setting", "")];
        for device in session.state().into_iter().flat_map(|state| &state.devices) {
            for option in &device.options {
                if scene.options.get(&device.id).is_some_and(|all| all.contains_key(&option.id))
                    || scene_option(device, &option.id).is_none()
                {
                    continue;
                }
                let key = format!("{}/{}", device.id, option.id);
                available.push(choice(key, title(option), names.device(&device.id)));
            }
        }
        data.set_available_options(self.available.choices(available, ""));
        let mut rows = Vec::new();
        for (device, options) in &scene.options {
            for (id, value) in options {
                let key = format!("{device}/{id}");
                let mut row = OptionRow {
                    id: key.as_str().into(),
                    group: names.device(device).into(),
                    name: id.as_str().into(),
                    note: "Unavailable".into(),
                    ..Default::default()
                };
                if let Some(option) = current(session, device, id).filter(|opt| opt.kind.fits(value)) {
                    row.name = title(option).into();
                    row.note = Default::default();
                    match (&option.kind, value) {
                        (OptionKind::Switch, OptionValue::Switch(on)) => (row.look, row.on) = (OptionLook::Toggle, *on),
                        (OptionKind::Choice(items), OptionValue::Choice(chosen)) => {
                            row.look = OptionLook::List;
                            let items = items.iter().map(|item| choice(item.id.as_str(), item.name.as_str(), ""));
                            row.choices = self.lists.entry(key).or_default().choices(items, chosen);
                        }
                        (OptionKind::Number { min, max, step, unit }, OptionValue::Number(number)) => {
                            row.look = OptionLook::Number;
                            row.number = Number {
                                value: *number,
                                least: *min,
                                most: *max,
                                step: *step,
                                unit: unit.as_str().into(),
                                is_clock: false,
                            };
                        }
                        _ => row.note = "Unavailable".into(),
                    }
                }
                rows.push(row);
            }
        }
        self.lists.retain(|key, _| rows.iter().any(|row| row.id.as_str() == key && row.look == OptionLook::List));
        data.set_settings(self.selected.show(rows));
    }
}

fn title(option: &DeviceOption) -> String {
    if option.group.is_empty() { option.name.clone() } else { format!("{} · {}", option.group, option.name) }
}
