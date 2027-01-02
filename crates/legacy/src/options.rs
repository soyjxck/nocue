// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/{glaivergb,m65prorgb,scimitarrgb,ironclaw,darkcorergbseWU,...}/<model>.go
// saveDeviceProfile, toggleDPI, updateMouseDPI, setAngleSnapping, setLiftHeight, setButtonOptimization.
// Polling from k70rgb/k70rgb.go UpdatePollingRate. Red brightness from k70lux/k70lux.go setDeviceColor. GPL-3.0-or-later.
// Minimum DARK CORE lift height from ckb-next src/daemon/dpi.c (GPL-2.0-only, fact only).
use crate::{
    bindings::{Action, Bindings},
    model::{Format, Model, MouseKind},
};
use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult},
    option::{Choice, DeviceOption, OptionKind, OptionValue, Options},
};

pub(crate) fn invalid() -> DeviceError {
    DeviceError::not_allowed("Choose a setting and value available for this device.")
}

pub(crate) fn polling_value(period: u8) -> Option<OptionValue> {
    match period {
        1 | 2 | 4 | 8 => Some(OptionValue::Choice((1000 / u16::from(period)).to_string())),
        _ => None,
    }
}

fn option(id: &str, name: &str, group: &str, kind: OptionKind, value: OptionValue, is_kept: bool) -> DeviceOption {
    DeviceOption { id: id.into(), name: name.into(), group: group.into(), kind, usual: value.clone(), value, is_kept, reopens: false }
}
fn number(id: &str, name: &str, group: &str, range: std::ops::RangeInclusive<i32>, unit: &str, value: i32) -> DeviceOption {
    let kind = OptionKind::Number { min: *range.start(), max: *range.end(), step: 1, unit: unit.into() };
    option(id, name, group, kind, OptionValue::Number(value), false)
}

pub(crate) fn available(model: Model, period: u8) -> Vec<DeviceOption> {
    use MouseKind::*;
    let mut list = vec![];
    if model.polling
        && let Some(value) = polling_value(period)
    {
        let rates = [125, 250, 500, 1000].map(|hz| Choice { id: hz.to_string(), name: format!("{hz} Hz") });
        list.push(option("polling", "Polling rate", "USB", OptionKind::Choice(rates.into()), value, true));
    }
    if model.monochrome() {
        // These settings only affect the colours we send. No special key or DPI access is needed.
        list.push(number("brightness", "Brightness", "Lights", 0..=100, "%", 100));
        let sources = [("red", "Red channel only"), ("max", "Brightest channel"), ("average", "Average of all channels")]
            .map(|(id, name)| Choice { id: id.into(), name: name.into() });
        list.push(option(
            "mono",
            "Brightness source",
            "Lights",
            OptionKind::Choice(sources.into()),
            OptionValue::Choice("red".into()),
            false,
        ));
    }
    let (Format::Mouse(kind), Some((min, max))) = (model.format, model.dpi) else { return list };
    let stages = if matches!(kind, Ironclaw | Nightsword | DarkCore { .. }) { 3 } else { 5 };
    let sniper = if matches!(kind, Glaive | M65Pro | M65Elite | Scimitar) { 400 } else { 200 };
    let values = [sniper, 800, 1500, 3000, 6000, 9000];
    for (stage, &sensitivity) in values.iter().enumerate().take(stages + 1) {
        let group = if stage == 0 { "Sniper".into() } else { format!("Stage {stage}") };
        list.push(number(&format!("dpi{stage}"), "Sensitivity", &group, i32::from(min)..=i32::from(max), "DPI", sensitivity));
        if kind != Glaive && !(kind == Ironclaw && stage == 0) {
            let color = indicator(kind, stage);
            list.push(option(&format!("color{stage}"), "Indicator colour", &group, OptionKind::Color, OptionValue::Color(color), false));
        }
    }
    let usual = if kind == Glaive { 1 } else { 2 };
    if model.dark_core() {
        // Without a light stream the user opts into software mode independently.
        // Each PC profile remembers its selected stage, including changes made with the buttons.
        list.push(option(
            "software",
            "Use software DPI without button assignments",
            "Mouse",
            OptionKind::Switch,
            OptionValue::Switch(false),
            false,
        ));
        list.push(number("profile", "Active DPI profile", "Mouse", 1..=3, "", 1));
        for (id, n, initial) in [("stage", 1, usual), ("stage2", 2, 3), ("stage3", 3, 1)] {
            list.push(number(id, &format!("Profile {n} stage"), "Mouse", 1..=3, "", initial));
        }
    } else {
        list.push(number("stage", "Active stage", "Mouse", 1..=stages as i32, "", usual));
    }
    if kind != HarpoonPro {
        list.push(option("snap", "Angle snapping", "Mouse", OptionKind::Switch, OptionValue::Switch(false), false));
    }
    if matches!(kind, Glaive | M65Pro | Scimitar | ScimitarElite | DarkCore { .. }) {
        // DARK CORE lists 2..4 in OpenLinkHub, but ckb-next rejects values below 3.
        let min = if model.dark_core() { 3 } else { 2 };
        let max = if kind == M65Pro || model.dark_core() { 4 } else { 6 };
        list.push(number("lift", "Lift height", "Mouse", min..=max, "", 3));
    }
    if kind == Glaive {
        let choices = ["Extreme", "Very fast", "Fast", "Normal"]
            .iter()
            .enumerate()
            .map(|(i, s)| Choice { id: (i + 1).to_string(), name: (*s).into() })
            .collect();
        list.push(option("response", "Button response", "Mouse", OptionKind::Choice(choices), OptionValue::Choice("2".into()), true));
    } else if kind == M65Elite {
        list.push(option("optimize", "Optimise button response", "Mouse", OptionKind::Switch, OptionValue::Switch(false), true));
    }
    list
}

// Profiles live on the PC. Only the resulting frame goes to the lights.
pub(crate) fn controls(model: Model, list: &mut Vec<DeviceOption>, keys: &Bindings) {
    let has = |action| keys.bindings.iter().any(|b| b.action == action);
    if has(Action::Lock) {
        list.push(option("lock", "Disable the Windows key", "Keyboard", OptionKind::Switch, OptionValue::Switch(false), false));
        for (id, shortcut) in [("lock.alt_tab", "Alt+Tab"), ("lock.alt_f4", "Alt+F4"), ("lock.shift_tab", "Shift+Tab")] {
            list.push(option(
                id,
                &format!("Also disable {shortcut}"),
                "Windows key lock",
                OptionKind::Switch,
                OptionValue::Switch(false),
                false,
            ));
        }
    }
    if has(Action::Profile) && !model.dark_core() {
        list.push(number("profile", "Lighting profile", "Lights", 1..=3, "", 1));
        for (index, value) in [100, 66, 33].into_iter().enumerate() {
            let n = index + 1;
            list.push(number(&format!("brightness{n}"), &format!("Profile {n} brightness"), "Lights", 0..=100, "%", value));
        }
    } else if has(Action::Lock) && !model.monochrome() {
        list.push(number("brightness", "Brightness", "Lights", 0..=100, "%", 100));
    }
}

pub(crate) fn local(id: &str) -> bool {
    matches!(id, "lock" | "profile" | "stage2" | "stage3" | "software" | "mono") || id.starts_with("lock.") || id.starts_with("brightness")
}

fn indicator(kind: MouseKind, stage: usize) -> Rgb {
    use MouseKind::*;
    let rgb = match kind {
        GlaivePro | Ironclaw | Nightsword | DarkCore { .. } => {
            if stage == 0 {
                0xffff00
            } else {
                0x00ff00
            }
        }
        M65Pro | M65Elite => [if kind == M65Pro { 0x008080 } else { 0xffff00 }, 0xff0000, 0xffffff, 0x00ff00, 0x800080, 0x00bfff][stage],
        Scimitar => [0x008080, 0xff0000, 0xffffff, 0x00ff00, 0xffff00, 0x0000ff][stage],
        _ => [0xffff00, 0xff0000, 0xffa500, 0xffff00, 0x00ff00, 0x0000ff][stage],
    };
    Rgb::new((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

// The fourth byte selects passing (0) or stored (1) DPI settings. OLH also sends 1 on
// some lift and snapping changes. Only the live bank is allowed here.
fn dpi(list: &[DeviceOption], stage: u8, kind: MouseKind) -> DeviceResult<Vec<u8>> {
    let value = |id: String| list.iter().find(|o| o.id == id).map(|o| &o.value);
    let Some(OptionValue::Number(n)) = value(format!("dpi{stage}")) else { return Err(invalid()) };
    let [lo, hi] = u16::try_from(*n).map_err(|_| invalid())?.to_le_bytes();
    let Rgb { r, g, b } = match value(format!("color{stage}")) {
        Some(OptionValue::Color(c)) => *c,
        None if kind == MouseKind::Glaive => Rgb::BLACK,
        None if kind == MouseKind::Ironclaw && stage == 0 => Rgb::new(255, 255, 0),
        _ => return Err(invalid()),
    };
    Ok(vec![7, 0x13, 0xd0 + stage, 0, 0, lo, hi, lo, hi, r, g, b])
}

pub(crate) fn packet(model: Model, list: &[DeviceOption], item: &DeviceOption) -> DeviceResult<Vec<u8>> {
    use OptionValue::*;
    let command = match (item.id.as_str(), &item.value) {
        // Kept. The button commands have no proven readback. Apply only on a user change.
        ("response", Choice(speed)) => vec![7, 0x13, 0x20, 0, speed.parse().map_err(|_| invalid())?],
        ("optimize", Switch(on)) => vec![7, 0x30, 0, 0, u8::from(*on) + 1],
        ("polling", Choice(rate)) => {
            let period = match rate.as_str() {
                "1000" => 1,
                "500" => 2,
                "250" => 4,
                "125" => 8,
                _ => return Err(invalid()),
            };
            vec![7, 0x0a, 0, 0, period]
        }
        // Passing. Only change the live DPI bank.
        ("snap", Switch(on)) => vec![7, 0x13, 4, 0, u8::from(*on)],
        ("stage", Number(n)) => vec![7, 0x13, 2, 0, *n as u8],
        ("lift", Number(n)) => vec![7, 0x13, 3, 0, *n as u8],
        (id, _) => {
            let Format::Mouse(kind) = model.format else { return Err(invalid()) };
            let stage = id.strip_prefix("dpi").or_else(|| id.strip_prefix("color")).ok_or_else(invalid)?;
            return dpi(list, stage.parse().map_err(|_| invalid())?, kind);
        }
    };
    Ok(command)
}

// Each of these mice has exactly one kept option without a readback.
// Show its last saved value until an explicit change, never send it on open.
pub(crate) fn assumed(id: &str) -> bool {
    matches!(id, "response" | "optimize")
}

// Both fields of a stage travel together. Restore each passing packet at most once.
pub(crate) fn restore(model: Model, list: &mut [DeviceOption], options: &Options) -> DeviceResult<Vec<Vec<u8>>> {
    // The Windows lock itself lasts only for this connection. Its shortcut choices persist.
    for item in list.iter_mut().filter(|o| o.id != "lock" && (!o.is_kept || assumed(&o.id))) {
        if let Some(value) = options.get(&item.id).filter(|v| item.kind.fits(v)) {
            item.value = value.clone();
        }
    }
    let mut commands = vec![];
    for item in list.iter().filter(|o| !o.is_kept && !local(&o.id) && options.get(&o.id) == Some(&o.value)) {
        let command = packet(model, list, item)?;
        if !commands.contains(&command) {
            commands.push(command);
        }
    }
    Ok(commands)
}
