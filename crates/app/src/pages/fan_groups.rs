// SPDX-License-Identifier: GPL-3.0-or-later
//! A fan belongs to at most one group. Its owner can place fans from several controllers on the same radiator.
use nocue_core::{
    config::{FanGroup, MAX_GROUP_FANS, MAX_GROUPS, channel_key},
    device::ChannelKind,
    state::{ChannelState, SystemState},
};
use nocue_window::{Choice, DevicesData, FanGroupsData, GroupFan, MainWindow};
use slint::ComponentHandle;

use crate::{
    app::Cx,
    logic::{
        groups, hardware, names, origin,
        session::{Pace, Session},
    },
    rows::{Rows, choice},
    shell::{Body, Question},
};

#[derive(Default)]
pub struct FanGroups {
    pub selected: String,
    groups: Rows<Choice>,
    locations: Rows<Choice>,
    fans: Rows<GroupFan>,
}

fn fan<'a>(hardware: &'a SystemState, key: &str) -> Option<&'a ChannelState> {
    let (device, part) = key.split_once('/')?;
    hardware.channels.iter().find(|c| c.kind == ChannelKind::Fan && c.device_id == device && c.key == part)
}

pub fn flash(cx: &mut Cx<'_>, key: &str) {
    let Some(state) = cx.core.session.state() else { return };
    let Some(channel) = fan(state, key) else { return };
    if let Some(zone) = hardware::light_in(state, channel) {
        cx.flash(origin::zone_key(&channel.device_id, &zone.id));
    }
}

impl FanGroups {
    fn current<'a>(&self, session: &'a Session) -> Option<&'a FanGroup> {
        session.groups().iter().find(|group| group.id == self.selected)
    }

    pub fn name(&self, cx: &mut Cx<'_>, create: bool) {
        let groups = cx.core.session.groups().to_vec();
        let (id, value, title, accept) = if create {
            if groups.len() >= MAX_GROUPS {
                return;
            }
            (String::new(), groups::free_name(&groups, false), "New fan group", "Create")
        } else if let Some(group) = self.current(&cx.core.session) {
            (group.id.clone(), group.name.clone(), "Rename fan group", "Rename")
        } else {
            return;
        };
        let except = id.clone();
        cx.shell.ask(Question {
            title: title.into(),
            text: String::new(),
            accept,
            body: Body::Name { label: "Name", value, problem: Box::new(move |name| groups::problem_with(&groups, name, &except)) },
            then: Box::new(move |app, body| {
                let Body::Name { value, .. } = body else { return };
                let name = value.trim().to_owned();
                app.devices(|page, cx| {
                    cx.core.session.change_groups(Pace::Click, cx.now(), |groups| {
                        if groups::problem_with(groups, &name, &id).is_some() {
                            return;
                        }
                        if create && groups.len() < MAX_GROUPS {
                            let id = groups::free_id(groups);
                            page.groups.selected = id.clone();
                            groups.push(FanGroup { id, name, ..Default::default() });
                        } else if let Some(group) = groups.iter_mut().find(|g| g.id == id) {
                            group.name = name;
                        }
                    });
                });
            }),
        });
    }

    pub fn remove(&self, cx: &mut Cx<'_>) {
        let Some(group) = self.current(&cx.core.session).cloned() else { return };
        cx.shell.ask(Question::new(
            format!("Delete {}?", group.name),
            "This removes the group and its curves from all profiles. Fans keep their individual settings. Undo restores the group only.",
            "Delete",
            move |app| {
                app.core.session.change_groups(Pace::Click, app.core.now(), |groups| groups.retain(|g| *g != group));
            },
        ));
    }

    pub fn mount(&self, cx: &mut Cx<'_>, device: &str) {
        let pump = |c: &ChannelState| c.kind == ChannelKind::Pump && c.device_id == device;
        if !device.is_empty() && !cx.core.session.hardware().is_some_and(|h| h.channels.iter().any(pump)) {
            return;
        }
        cx.core.session.change_groups(Pace::Click, cx.now(), |groups| {
            if let Some(group) = groups.iter_mut().find(|g| g.id == self.selected) {
                group.radiator_of = (!device.is_empty()).then(|| device.into());
            }
        });
    }

    pub fn assign(&self, cx: &mut Cx<'_>, key: &str, member: bool) {
        let session = &cx.core.session;
        let Some(group) = self.current(session) else { return };
        if group.fans.iter().any(|f| f == key) == member {
            return;
        }
        // An absent member can be removed, but only a real fan can be added.
        if member && (group.fans.len() >= MAX_GROUP_FANS || session.hardware().and_then(|h| fan(h, key)).is_none()) {
            return;
        }
        cx.core.session.change_groups(Pace::Click, cx.now(), |groups| {
            groups::put(groups, key, member.then_some(&self.selected), None);
        });
    }

    pub fn shift(&self, cx: &mut Cx<'_>, key: &str, by: i32) {
        cx.core.session.change_groups(Pace::Click, cx.now(), |groups| {
            if let Some(group) = groups.iter_mut().find(|g| g.id == self.selected) {
                groups::shift(std::slice::from_mut(group), key, by);
            }
        });
    }

    pub fn show(&mut self, cx: &Cx<'_>, window: &MainWindow, hardware: &SystemState) {
        let session = &cx.core.session;
        let names = session.names();
        let data = window.global::<FanGroupsData>();
        let groups = session.groups();
        let current = self.current(session).or_else(|| groups.first());
        self.selected = current.map(|g| g.id.clone()).unwrap_or_default();
        let choices = groups.iter().map(|g| choice(g.id.as_str(), g.name.as_str(), names::count(g.fans.len(), "fan")));
        data.set_groups(self.groups.choices(choices, &self.selected));
        data.set_can_add(groups.len() < MAX_GROUPS);
        let hint = session
            .state()
            .ok_or("Waiting for current fan and temperature readings.")
            .and_then(|state| super::cooling::split::available(session, state));
        data.set_can_build_profile(hint.is_ok());
        data.set_profile_hint(match hint {
            Ok(()) => "Radiator fans follow coolant. Case fans follow the hotter of CPU and GPU. Select the new profile in Cooling to start using it.",
            Err(reason) => reason,
        }.into());
        data.set_can_undo(session.can_undo_groups());
        window.global::<DevicesData>().set_can_flash(session.can_change() && cx.shell.flashing.is_none());
        let Some(group) = current else { return };
        data.set_full(group.fans.len() >= MAX_GROUP_FANS);
        let location = group.radiator_of.as_deref().unwrap_or_default();
        let mut locations = vec![choice("", "Case", "")];
        let has_pump = |c: &hardware::Controller<'_>| c.channels.iter().any(|c| c.kind == ChannelKind::Pump);
        for cooler in hardware::controllers(hardware).iter().filter(|c| has_pump(c)) {
            locations.push(choice(cooler.id, format!("Radiator · {}", names.device(cooler.id)), ""));
        }
        if !locations.iter().any(|item| item.id == location) {
            locations.push(choice(location, format!("Radiator · {}", names.device(location)), "Disconnected"));
        }
        data.set_locations(self.locations.choices(locations, location));

        // Members keep their chosen order, including any temporarily unplugged fan. The other fans follow in port order.
        let others = hardware
            .channels
            .iter()
            .filter(|c| c.kind == ChannelKind::Fan)
            .map(|c| channel_key(&c.device_id, &c.key))
            .filter(|key| !group.fans.contains(key));
        let rows = group.fans.iter().cloned().chain(others).enumerate().filter_map(|(i, key)| {
            let (device, part) = key.split_once('/')?;
            let member = i < group.fans.len();
            let channel = fan(hardware, &key);
            let detail = match channel {
                None => "Disconnected",
                Some(_) if member => &group.name,
                Some(c) => groups::group_of(groups, c).map_or("Ungrouped", |other| other.name.as_str()),
            };
            Some(GroupFan {
                name: names.channel(device, part).into(),
                detail: format!("{} · {detail}", names.device(device)).into(),
                can_flash: channel.and_then(|c| hardware::light_in(hardware, c)).is_some(),
                member,
                can_move_up: member && i > 0,
                can_move_down: member && i + 1 < group.fans.len(),
                key: key.into(),
            })
        });
        data.set_fans(self.fans.show(rows));
    }
}
