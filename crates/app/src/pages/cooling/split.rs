// SPDX-License-Identifier: GPL-3.0-or-later
//! Build a separate, inactive profile from confirmed motor groups. Never infer wiring from LED order.
use super::*;
use crate::logic::session::Session;

fn coolant(state: &SystemState, owner: &str) -> Option<String> {
    let id = hardware::coolant_id(owner);
    if measured(state, &id) {
        return Some(id);
    }
    // Single-controller reports may have only an unqualified reading.
    if let [controller] = hardware::controllers(state).as_slice()
        && controller.id == owner
        && measured(state, ids::COOLANT)
    {
        return Some(ids::COOLANT.into());
    }
    None
}

fn measured(state: &SystemState, id: &str) -> bool {
    state.values.get(id).is_some_and(|v| v.is_finite() && *v > 0.0)
        && state.sensors.iter().any(|s| s.id == id && s.kind == SensorKind::Temperature)
}

pub(crate) fn available(session: &Session, state: &SystemState) -> Result<(), &'static str> {
    let groups = session.groups();
    let mounted = |radiator| groups.iter().any(|g| !g.fans.is_empty() && g.radiator_of.is_some() == radiator);
    if !mounted(true) || !mounted(false) {
        return Err("Assign fans to at least one case group and one radiator group first.");
    }
    if !measured(state, ids::CPU_GPU_TEMPERATURE) {
        if cfg!(windows) && !measured(state, ids::CPU_TEMPERATURE) && session.info().is_some_and(|info| !info.memory_driver_installed) {
            return Err(
                "The CPU temperature needs the PawnIO driver. Run noCUE Setup again and choose it, or pick another sensor in Cooling.",
            );
        }
        return Err("Waiting for CPU and GPU temperatures. You can still choose a different sensor in Cooling.");
    }
    for group in groups.iter().filter(|g| !g.fans.is_empty()) {
        if group.radiator_of.as_deref().is_some_and(|owner| coolant(state, owner).is_none()) {
            return Err("Waiting for a coolant reading from each radiator. Check the group locations.");
        }
        if group.fans.iter().any(|fan| {
            let Some((device, key)) = fan.split_once('/') else { return true };
            !state.channels.iter().any(|c| c.kind == ChannelKind::Fan && c.device_id == device && c.key == key)
        }) {
            return Err("Check the group assignments. At least one fan is missing.");
        }
    }
    Ok(())
}

fn proposed(core: &Core) -> Option<CoolingProfile> {
    let session = &core.session;
    let state = session.state().filter(|_| session.can_change())?;
    available(session, state).ok()?;
    let mut profile = profiles::shown(&*core.parts.profiles, session)?;
    let balanced = &core.parts.profiles.built_in().iter().find(|p| p.id == profiles::BALANCED)?.fans;
    profile.of_groups.clear();
    profile.groups.retain(|id, _| session.groups().iter().any(|group| &group.id == id));
    for group in session.groups().iter().filter(|g| !g.fans.is_empty()) {
        let mut rule = balanced.clone();
        if let Some(owner) = &group.radiator_of {
            rule.sensor_id = coolant(state, owner)?;
        } else {
            rule.sensor_id = ids::CPU_GPU_TEMPERATURE.into();
            // Inverse of the engine's chip-to-coolant scale. The Balanced points
            // from 30 to 48 °C become 45 to 90 °C, preserving each duty.
            for point in &mut rule.points {
                point.temperature = 45.0 + (point.temperature - 30.0) * 2.5;
            }
        }
        profile.groups.insert(group.id.clone(), rule);
        for fan in &group.fans {
            profile.overrides.remove(fan);
        }
    }
    Some(profile)
}

pub(crate) fn create(cx: &mut Cx<'_>) {
    if !has_room(cx) {
        return;
    }
    let Some(source) = proposed(cx.core) else { return };
    let Some(config) = cx.core.session.cooling() else { return };
    let groups = cx.core.session.groups().to_vec();
    let count = |radiator| groups.iter().filter(|g| g.radiator_of.is_some() == radiator).map(|g| g.fans.len()).sum::<usize>();
    let name = profiles::free_name(&*cx.core.parts.profiles, config, "Case and radiator");
    let text = format!(
        "Radiator fans ({}) will follow their coolant. Case fans ({}) will follow the hotter of CPU and GPU. This copy uses Balanced curves for grouped fans, replacing their individual rules. It keeps the pump and ungrouped fans from {}. Your current profile stays active.",
        count(true),
        count(false),
        source.name
    );
    ask_for_name(cx, "Create a cooling profile?", &text, "Create", name, None, move |app, name| {
        app.devices(|page, cx| {
            if !page.grouping || !has_room(cx) {
                return;
            }
            let Some(config) = cx.core.session.cooling() else { return };
            if cx.core.session.groups() != groups
                || proposed(cx.core).as_ref() != Some(&source)
                || profiles::problem_with(&*cx.core.parts.profiles, config, &name, None).is_some()
            {
                cx.shell.complain("The setup changed. Check the groups, readings and name, then try again.");
                return;
            }
            let id = profiles::free_id(config);
            let now = cx.now();
            cx.core.session.change_cooling(Pace::Click, now, |config| {
                config.profiles.push(CoolingProfile { id, name, built_in: false, ..source });
            });
            cx.shell.tell("Select the new profile in Cooling when you want to use it.", now);
        });
    });
}

#[cfg(all(windows, test))]
#[test]
fn a_missing_driver_is_distinguished_from_waiting_for_a_sensor() {
    use nocue_core::ipc::{Request, Response, ServiceEvent, ServiceInfo};
    use std::time::Duration;
    let mut session = Session::new(Duration::ZERO);
    session.on_event(ServiceEvent::Connected, Duration::ZERO);
    for (ticket, request) in session.poll(Duration::ZERO) {
        let reply = match request {
            Request::Info => Response::Info(ServiceInfo { version: "test".into(), memory_driver_installed: false, read_only: false }),
            Request::Config => Response::Config(crate::demo::data::config()),
            _ => continue,
        };
        session.on_answer(ticket, Ok(reply), Duration::ZERO);
    }
    let mut state = SystemState::default();
    assert!(available(&session, &state).unwrap_err().contains("PawnIO"));
    state.sensors.push(nocue_core::sensor::SensorInfo::new(ids::CPU_TEMPERATURE, "CPU", SensorKind::Temperature));
    state.values.insert(ids::CPU_TEMPERATURE.into(), 50.0);
    assert!(available(&session, &state).unwrap_err().starts_with("Waiting"));
}
