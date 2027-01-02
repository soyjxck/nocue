// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/scufenvisionpro{W,WU,V2W,V2WU}/*.go, setupAnalogDevices,
// saveDeviceProfile, setVibrationModuleValues and setDeviceColor. Nikola Jurkovic, GPL-3.0-or-later.
//! Every change starts from the controller's current settings. Preserve the other axes, dead
//! zone and motor. A readback failure never turns an old PC profile into a controller default.
use std::hash::{BuildHasher, Hasher, RandomState};

use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult},
    limit::Limit,
    option::{Choice, DeviceOption, OptionKind, OptionValue},
};

use super::protocol::{BUTTONS, CURVES, LIGHTS, Link, optional, unconfirmed};

pub(super) const ACCESS: &str = "scuf.control";
pub(super) const LOCKED: &str = "monitor";

// The host persists choices. A saved choice must never unlock another controller or connection.
pub(super) fn permit() -> String {
    format!("allow.{:016x}", RandomState::new().build_hasher().finish())
}

pub(super) fn consent(permit: &str, active: bool) -> DeviceOption {
    DeviceOption {
        id: ACCESS.into(),
        group: "Controller".into(),
        name: "Controller settings".into(),
        kind: OptionKind::Choice(vec![
            Choice { id: LOCKED.into(), name: "Battery only".into() },
            Choice { id: permit.into(), name: "Allow changes for this connection".into() },
        ]),
        value: OptionValue::Choice(if active { permit } else { LOCKED }.into()),
        usual: OptionValue::Choice(LOCKED.into()),
        is_kept: false,
        reopens: false,
    }
}

#[derive(Clone, Copy)]
struct Axis {
    id: &'static str,
    name: &'static str,
    init: u8,
    zones: [u8; 2],
}

const AXES: [Axis; 4] = [
    Axis { id: "stick.left", name: "Left stick", init: 0x80, zones: [0x7c, 0xdd] },
    Axis { id: "stick.right", name: "Right stick", init: 0x81, zones: [0x7d, 0xde] },
    Axis { id: "trigger.left", name: "Left trigger", init: 0x7e, zones: [0x7a, 0xdb] },
    Axis { id: "trigger.right", name: "Right trigger", init: 0x7f, zones: [0x7b, 0xdc] },
];

#[derive(Clone, Copy)]
enum Field {
    Zone(Axis, usize),
    Motor(u8),
    Point { index: usize, input: u8 },
    Color,
}

struct Setting {
    field: Field,
    option: DeviceOption,
}

fn number(field: Field, id: String, group: &str, name: &str, current: u8, highest: u8) -> Setting {
    let value = OptionValue::Number(i32::from(current));
    let option = DeviceOption {
        id,
        group: group.into(),
        name: name.into(),
        kind: OptionKind::Number { min: 0, max: i32::from(highest), step: 1, unit: "%".into() },
        value: value.clone(),
        usual: value,
        is_kept: true,
        reopens: false,
    };
    Setting { field, option }
}

fn level(link: &Link, register: u8, max: u8, limit: &Limit) -> DeviceResult<u8> {
    let [value] = link.get(register, limit)?;
    if value > max {
        return Err(unconfirmed());
    }
    Ok(value)
}

fn zones(link: &Link, axis: Axis, limit: &Limit) -> DeviceResult<[u8; 2]> {
    // The reference selects this axis with a zero-valued SET. Never reset an unknown preset.
    level(link, axis.init, 0, limit)?;
    let [inner, outer] = axis.zones;
    Ok([level(link, inner, 15, limit)?, level(link, outer, 15, limit)?])
}

fn curves(link: &Link, limit: &Limit) -> DeviceResult<[u8; 59]> {
    let table = link.read(&CURVES, limit)?;
    if !table.starts_with(&[0x26, 0, 4]) {
        return Err(unconfirmed());
    }
    // Exactly four ordered records. The controller must retain neutral and full travel.
    for (id, row) in (0u8..).zip(table[3..].as_chunks::<14>().0) {
        if !row.starts_with(&[id, 6, 0, 0]) || !row.ends_with(&[100, 100]) {
            return Err(unconfirmed());
        }
        for [[x, y], [next_x, next_y]] in row[2..].as_chunks::<2>().0.array_windows() {
            if x >= next_x || y >= next_y {
                return Err(unconfirmed());
            }
        }
    }
    Ok(table)
}

// One static zone in OpenLinkHub. Do not replace a pattern or mistake a blank reply for black.
fn color(link: &Link, limit: &Limit) -> DeviceResult<Rgb> {
    let channels = link.read(&LIGHTS, limit)?;
    let [r, g, b] = *channels.as_chunks::<9>().0.first_chunk().ok_or_else(unconfirmed)?;
    let uniform = |plane: [u8; 9]| {
        let value = plane[0];
        (value != 0 && plane == [value; 9]).then_some(value).ok_or_else(unconfirmed)
    };
    Ok(Rgb::new(uniform(r)?, uniform(g)?, uniform(b)?))
}

pub(super) struct Settings {
    items: Vec<Setting>,
    pub(super) buttons: bool,
}

impl Settings {
    pub(super) fn discover(link: &Link, limit: &Limit) -> DeviceResult<Option<Self>> {
        link.onboard(limit)?;
        let mut items = Vec::new();
        for axis in AXES {
            let Some([inner, outer]) = optional(zones(link, axis, limit), limit)? else { continue };
            for (i, suffix, name, value) in [(0, "inner", "Inner dead zone", inner), (1, "outer", "Outer dead zone", outer)] {
                let id = format!("{}.deadzone.{suffix}", axis.id);
                items.push(number(Field::Zone(axis, i), id, axis.name, name, value, 15));
            }
        }
        for (reg, id, name) in [(0x84, "vibration.left", "Left motor"), (0x85, "vibration.right", "Right motor")] {
            if let Some(value) = optional(level(link, reg, 100, limit), limit)? {
                items.push(number(Field::Motor(reg), id.into(), "Vibration", name, value, 100));
            }
        }
        let table = optional(curves(link, limit), limit)?;
        if let Some(table) = &table {
            for (n, axis) in AXES.iter().enumerate() {
                for point in 1..=4 {
                    let index = 6 + n * 14 + point * 2;
                    let x = table[index - 1];
                    let id = format!("{}.response.{x}", axis.id);
                    let name = format!("Output at {x}% travel");
                    items.push(number(Field::Point { index, input: x }, id, axis.name, &name, table[index], 100));
                }
            }
        }
        if let Some(rgb) = optional(color(link, limit), limit)? {
            let value = OptionValue::Color(rgb);
            let option = DeviceOption {
                id: "light.color".into(),
                name: "Static colour".into(),
                group: "Lighting".into(),
                kind: OptionKind::Color,
                value: value.clone(),
                usual: value,
                is_kept: false,
                reopens: false,
            };
            items.push(Setting { field: Field::Color, option });
        }
        let routes = optional(link.read(&BUTTONS, limit), limit)?;
        link.onboard(limit)?;
        // Readable scalar properties alone do not establish support for changes in onboard mode.
        // Never try a software-mode takeover or a test SET to find out.
        if routes.is_none() && table.is_none() && !items.iter().any(|item| matches!(item.field, Field::Color)) {
            return Ok(None);
        }
        let buttons = routes == Some([1; 32]);
        if items.is_empty() && !buttons {
            return Err(unconfirmed());
        }
        let mut settings = Self { items, buttons };
        if let Some(table) = &table {
            settings.refresh_points(table)?;
        }
        Ok(Some(settings))
    }

    pub(super) fn options(&self) -> impl Iterator<Item = DeviceOption> + '_ {
        self.items.iter().map(|item| item.option.clone())
    }

    fn refresh_points(&mut self, table: &[u8; 59]) -> DeviceResult<()> {
        for item in &mut self.items {
            let Field::Point { index, input } = item.field else { continue };
            let option = &mut item.option;
            if input != table[index - 1] {
                return Err(unconfirmed());
            }
            let min = i32::from(table[index - 2]) + 1;
            let max = i32::from(table[index + 2]) - 1;
            option.kind = OptionKind::Number { min, max, step: 1, unit: "%".into() };
            option.value = OptionValue::Number(i32::from(table[index]));
            if !option.kind.fits(&option.usual) {
                option.usual = option.value.clone();
            }
        }
        Ok(())
    }

    pub(super) fn change(&mut self, link: &Link, id: &str, value: &OptionValue, limit: &Limit) -> DeviceResult<()> {
        let invalid = || DeviceError::not_allowed("Choose an available controller setting and a value in range.");
        let item = self.items.iter_mut().find(|item| item.option.id == id && item.option.kind.fits(value)).ok_or_else(invalid)?;
        let number = || match value {
            OptionValue::Number(n) => u8::try_from(*n).map_err(|_| invalid()),
            _ => Err(invalid()),
        };
        link.onboard(limit)?;
        match item.field {
            Field::Motor(reg) => {
                let wanted = number()?;
                if level(link, reg, 100, limit)? != wanted {
                    link.vibration(reg, wanted, limit)?;
                    if level(link, reg, 100, limit)? != wanted {
                        return Err(unconfirmed());
                    }
                }
            }
            Field::Zone(axis, index) => {
                let mut pair = zones(link, axis, limit)?;
                let wanted = number()?;
                if pair[index] != wanted {
                    pair[index] = wanted;
                    link.dead_zone(axis.init, axis.zones[index], wanted, limit)?;
                    if zones(link, axis, limit)? != pair {
                        return Err(unconfirmed());
                    }
                }
            }
            Field::Point { index, .. } => {
                let mut table = curves(link, limit)?;
                let wanted = number()?;
                self.refresh_points(&table)?;
                if wanted <= table[index - 2] || wanted >= table[index + 2] {
                    return Err(unconfirmed());
                }
                if table[index] != wanted {
                    table[index] = wanted;
                    link.write(&CURVES, &table, limit)?;
                }
                return self.refresh_points(&table);
            }
            Field::Color => {
                let OptionValue::Color(rgb) = value else { return Err(invalid()) };
                let wanted = Rgb::new(rgb.r.max(1), rgb.g.max(1), rgb.b.max(1));
                if color(link, limit)? != wanted {
                    let mut planes = [0; 27];
                    for (plane, value) in planes.as_chunks_mut::<9>().0.iter_mut().zip([wanted.r, wanted.g, wanted.b]) {
                        plane.fill(value);
                    }
                    link.write(&LIGHTS, &planes, limit)?;
                }
                item.option.value = OptionValue::Color(wanted);
                return Ok(());
            }
        }
        link.onboard(limit)?;
        item.option.value = value.clone();
        Ok(())
    }
}
