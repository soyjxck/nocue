// SPDX-License-Identifier: GPL-3.0-or-later
//! Tells a device what the user has changed in its settings while it is open, and the settings what the user has changed at the device.
use crate::{lock, telemetry::Hub};
use nocue_core::{
    device::Device,
    limit::Limit,
    option::{DeviceOption, OptionValue, Options},
};

#[derive(Default)]
pub(crate) struct Change {
    /// It has to be opened again, because the change decides what it consists of.
    pub reopens: bool,
    /// For the log.
    pub problems: Vec<String>,
}

/// An option that the user has taken back is as usual again.
pub(crate) fn follow<T: Device + ?Sized>(device: &T, before: &Options, wanted: &Options, limit: &Limit) -> Change {
    let mut change = Change::default();
    for option in device.options() {
        let fits = |options: &Options| options.get(&option.id).filter(|value| option.kind.fits(value)).unwrap_or(&option.usual).clone();
        let value = fits(wanted);
        // The device has it already if this is what the user has changed there.
        if value == fits(before) || value == option.value {
            continue;
        }
        if option.reopens {
            change.reopens = true;
        } else if let Err(e) = device.set_option(&option.id, &value, limit) {
            change.problems.push(format!("Changing \"{}\" {:?} - {e}", option.name, e.fault));
        }
    }
    change
}

/// One option that the user has changed at the device itself, for example with the button for the sensitivity of a mouse.
pub(crate) struct Changed {
    pub device_id: String,
    pub option: String,
    pub value: OptionValue,
}

/// `shown`: how the options were when somebody last looked. Whoever stores the settings gets to know what is new. Until that has happened they say
/// something else than the device, and that is no reason to change it back: only a change of the settings is.
pub(crate) fn notice(hub: &Hub, id: &str, shown: &mut Vec<DeviceOption>, now: Vec<DeviceOption>) {
    if *shown == now {
        return;
    }
    for option in &now {
        if shown.iter().any(|old| old.id == option.id && old.value != option.value) {
            lock(&hub.changed).push(Changed { device_id: id.into(), option: option.id.clone(), value: option.value.clone() });
        }
    }
    *shown = now;
}
