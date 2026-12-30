// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/ccxt/ccxt.go resetLEDPorts, isCaseConnected, getLedDevices, getRgbDevices, UpdateExternalHubDeviceAmount;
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
];

const CASE_LEDS: u16 = 160;

fn zone(zones: &mut Vec<LedZone>, id: String, name: String, count: u16, shape: LedShape) {
    if count == 0 {
        return;
    }
    let offset = zones.iter().map(|z| z.count).sum();
    zones.push(LedZone { id, name, count: usize::from(count), offset, shape, places: vec![] });
}

fn case_zones(zones: &mut Vec<LedZone>, saved: &Options, options: &mut Vec<DeviceOption>) {
    let split = option(
        saved,
        options,
        DeviceOption {
            id: "case.strips".into(),
            name: "Control each strip separately".into(),
            group: "5000T RGB case".into(),
            kind: OptionKind::Switch,
            value: OptionValue::Switch(false),
            usual: OptionValue::Switch(false),
            is_kept: false,
            reopens: true,
        },
    );
    if split != Some(OptionValue::Switch(true)) {
        // Keep saved whole-case effects on the original external zone.
        zone(zones, "external1".into(), "5000T RGB case".into(), CASE_LEDS, LedShape::Strip);
        return;
    }
    // The XT's detected and manual layouts agree on wire order and counts, but disagree about which side is left.
    for side in 1..=2 {
        for (position, count) in [("top", 25), ("side", 30), ("bottom", 25)] {
            zone(zones, format!("case.{position}{side}"), format!("5000T {position} strip {side}"), count, LedShape::Strip);
        }
    }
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
        // Record zero describes the external header, but its colours follow the six fan headers in the frame.
        let detected = records.first().is_some_and(|&[a, b, lo, hi]| [a, b] == [2, 0] && u16::from_le_bytes([lo, hi]) == CASE_LEDS);
        let automatic = if detected { "5000T RGB case (detected)" } else { "Leave as configured" };
        let mut choices = vec![choice("auto", automatic), choice("none", "Nothing"), choice("5000t.1", "5000T RGB case")];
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
        let selected = match selected.as_ref() {
            Some(OptionValue::Choice(value)) => value.as_str(),
            _ => "auto",
        };
        if selected == "5000t.1" || (selected == "auto" && detected) {
            if !detected {
                overrides.push((0, vec![1], Some(CASE_LEDS)));
            }
            case_zones(&mut zones, saved, options);
        } else {
            if selected == "none" {
                overrides.push((0, vec![], None));
            }
            if let Some((key, qty)) = selected.split_once('.')
                && let Ok(qty) = qty.parse::<u8>()
                && let Some(&(_, name, code, leds, max)) = DEVICES.iter().find(|d| d.0 == key)
                && (1..=max).contains(&qty)
            {
                let kit = key == "xh305";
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
