// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/ccxt/ccxt.go resetLEDPorts, getLedDevices, getRgbDevices, UpdateExternalHubDeviceAmount;
// src/devices/cduo/cduo.go setupCommanderDuo, getLedDevices, and database/external/ccxt.json (GPL-3.0-or-later).
use crate::{
    data::records,
    model::{Board, Layout},
};
use nocue_bragi::Call;
use nocue_core::{
    device::{ChannelKind, DeviceError, DeviceResult, LedShape, LedZone},
    option::{Choice, DeviceOption, OptionKind, OptionValue, Options},
};

fn option(saved: &Options, list: &mut Vec<DeviceOption>, mut option: DeviceOption) -> Option<OptionValue> {
    let set = saved.get(&option.id).filter(|v| option.kind.fits(v)).cloned();
    option.value = set.clone().unwrap_or_else(|| option.usual.clone());
    list.push(option);
    set
}
fn choice(id: &str, name: &str) -> Choice {
    Choice { id: id.into(), name: name.into() }
}

pub(super) fn port_kind(number: usize, saved: &Options, options: &mut Vec<DeviceOption>) -> (ChannelKind, String) {
    let usual = OptionValue::Choice("unknown".into());
    let value = option(
        saved,
        options,
        DeviceOption {
            id: format!("port{number}.kind"),
            name: "What's connected".into(),
            group: format!("Fan port {number}"),
            kind: OptionKind::Choice(vec![choice("unknown", "Unsure (at least 50%)"), choice("pump", "Pump"), choice("fan", "Fan")]),
            value: usual.clone(),
            usual,
            is_kept: false,
            reopens: true,
        },
    );
    // Until identified, a port must follow the pump rule, even if a fan curve would ask it to stop.
    match value {
        Some(OptionValue::Choice(id)) if id == "fan" => (ChannelKind::Fan, format!("Fan {number}")),
        Some(OptionValue::Choice(id)) if id == "pump" => (ChannelKind::Pump, format!("Pump {number}")),
        _ => (ChannelKind::Pump, format!("Port {number}")),
    }
}

// Key, name, command, LEDs per item, maximum quantity. Kits also need the count table.
const DEVICES: &[(&str, &str, u8, u16, u8)] = &[
    ("strip", "RGB LED strip", 1, 10, 6),
    ("hd", "HD RGB fan", 4, 12, 6),
    ("ll", "LL RGB fan", 2, 16, 6),
    ("ml", "ML PRO RGB fan", 3, 4, 6),
    ("ql", "QL RGB fan", 6, 34, 6),
    ("eight", "8-LED fan", 5, 8, 6),
    ("xd7", "XD7 pump", 1, 36, 1),
    ("cx7", "CX7 or XC9 block", 1, 16, 1),
    ("xc5", "XC5 PRO or XC8 PRO block", 1, 8, 1),
    ("xd5", "XD5 pump", 1, 10, 2),
    ("gpu", "GPU block", 1, 16, 2),
    ("xd3", "XD3 pump", 1, 16, 2),
    ("xh305", "XH305i RGB or RGB PRO kit", 1, 26, 1),
    ("5000t", "5000T RGB case", 1, 160, 1),
];

fn zone(zones: &mut Vec<LedZone>, id: String, name: String, count: u16, shape: LedShape) {
    if count == 0 {
        return;
    }
    let offset = zones.iter().map(|z| z.count).sum();
    zones.push(LedZone { id, name, count: usize::from(count), offset, shape, places: vec![] });
}

pub(super) fn zones(
    call: &mut Call<'_>,
    board: Board,
    data: &[u8],
    saved: &Options,
    options: &mut Vec<DeviceOption>,
) -> DeviceResult<Vec<LedZone>> {
    let external = board.layout == Layout::External;
    let n = board.ports + usize::from(external);
    let records = records::<4>(data, n, n)?;
    let mut zones = vec![];
    let mut overrides = vec![];
    for (index, &[a, b, lo, hi]) in records.iter().enumerate().skip(usize::from(external)) {
        let number = index + usize::from(!external);
        let mut count = if [a, b] == [2, 0] { u16::from_le_bytes([lo, hi]) } else { 0 };
        if external {
            // Do not override an identified fan. Only empty headers can take a user-specified fan.
            if count > 255 {
                return Err(DeviceError::bad_reply("The controller reported too many LEDs."));
            }
            if count == 0 {
                let mut choices = vec![choice("auto", "Automatic"), choice("none", "Nothing")];
                choices.extend(DEVICES.iter().take(6).map(|&(key, name, ..)| choice(key, name)));
                let usual = OptionValue::Choice("auto".into());
                let chosen = option(
                    saved,
                    options,
                    DeviceOption {
                        id: format!("rgb{number}.device"),
                        name: "Connected lights".into(),
                        group: format!("RGB port {number}"),
                        kind: OptionKind::Choice(choices),
                        value: usual.clone(),
                        usual,
                        is_kept: true,
                        reopens: true,
                    },
                );
                if let Some(OptionValue::Choice(key)) = chosen
                    && key != "auto"
                {
                    let commands = if let Some(&(_, _, code, leds, _)) = DEVICES.iter().find(|d| d.0 == key) {
                        count = leds;
                        vec![code]
                    } else {
                        vec![]
                    };
                    overrides.push((index, commands, None));
                }
            }
        } else {
            // 50 is the maximum per ARGB header. A larger reported value is not trustworthy.
            let usual = OptionValue::Number(0);
            let chosen = option(
                saved,
                options,
                DeviceOption {
                    id: format!("rgb{number}.leds"),
                    name: "LED count (0 for automatic)".into(),
                    group: format!("ARGB port {number}"),
                    kind: OptionKind::Number { min: 0, max: 50, step: 1, unit: "LEDs".into() },
                    value: usual.clone(),
                    usual,
                    is_kept: true,
                    reopens: true,
                },
            );
            if let Some(OptionValue::Number(leds)) = chosen {
                if leds > 0 {
                    count = leds as u16;
                }
                // Clearing the override writes zero to 1D. The frame still contains the detected LEDs.
                overrides.push((index, vec![u8::from(leds > 0)], Some(leds as u16)));
            }
            if count > 50 {
                return Err(DeviceError::bad_reply("An ARGB port reported more than 50 LEDs."));
            }
        }
        let shape = if !external || count == 10 { LedShape::Strip } else { LedShape::Ring };
        zone(&mut zones, format!("rgb{number}"), format!("RGB port {number}"), count, shape);
    }
    if external {
        let mut choices = vec![choice("auto", "Leave as configured"), choice("none", "Nothing")];
        for &(key, name, _, _, max) in DEVICES {
            for qty in 1..=max {
                choices.push(choice(&format!("{key}.{qty}"), &format!("{qty} × {name}")));
            }
        }
        let usual = OptionValue::Choice("auto".into());
        let selected = option(
            saved,
            options,
            DeviceOption {
                id: "external.device".into(),
                name: "Connected lights".into(),
                group: "External RGB port".into(),
                kind: OptionKind::Choice(choices),
                usual: usual.clone(),
                value: usual,
                is_kept: true,
                reopens: true,
            },
        );
        if let Some(OptionValue::Choice(value)) = selected {
            if value == "none" {
                overrides.push((0, vec![], None));
            }
            if let Some((key, qty)) = value.split_once('.')
                && let Ok(qty) = qty.parse::<u8>()
                && let Some(&(_, name, code, leds, max)) = DEVICES.iter().find(|d| d.0 == key)
                && (1..=max).contains(&qty)
            {
                let kit = matches!(key, "xh305" | "5000t");
                let codes = if key == "strip" || kit { vec![1] } else { vec![code; usize::from(qty)] };
                overrides.push((0, codes, kit.then_some(leds)));
                for i in 1..=qty {
                    zone(
                        &mut zones,
                        format!("external{i}"),
                        format!("{name} {i}"),
                        leds,
                        if code == 1 { LedShape::Strip } else { LedShape::Ring },
                    );
                }
            }
        }
    }
    if !overrides.is_empty() {
        call.configure_ports(n, overrides.iter().any(|v| v.2.is_some()), |ports| {
            for (index, codes, count) in overrides {
                let port = ports.get_mut(index).ok_or_else(|| DeviceError::bad_reply("Missing lighting port."))?;
                port.commands = codes;
                if let Some(value) = count {
                    port.leds = value;
                }
            }
            Ok(())
        })?;
    }
    Ok(zones)
}
