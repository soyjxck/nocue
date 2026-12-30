// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/lsh/lsh.go UpdateLinkAdapter, SetCommanderDuoOverride, setupPortProtection,
// setDeviceProtection, pumpInnerLedPosition, writeColor and database/external/linkadapter.json (GPL-3.0-or-later).
use crate::{
    catalog::Role,
    chain::{Chain, Item},
};
use nocue_bragi::Call;
use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult, LedShape, LedZone},
    option::{Choice, DeviceOption, OptionKind, OptionValue, Options},
};

// Option id, name, LEDs per piece, largest supported set, command.
const ADAPTERS: &[(&str, &str, u16, u8, u8)] = &[
    ("ls350", "LS350 Aurora", 40, 5, 1),
    ("ls430", "LS430 Aurora", 49, 4, 1),
    ("5000t", "5000T RGB case", 204, 1, 28),
    ("9000d", "9000D AIRFLOW case", 22, 1, 1),
    ("qx", "QX RGB fan", 34, 6, 1),
    ("ll", "LL RGB fan", 16, 6, 1),
    ("eight", "8-LED fan", 8, 6, 1),
    ("strip", "RGB LED strip", 10, 6, 1),
    ("lc100", "LC100 starter kit", 81, 1, 1),
];

// OpenLinkHub's LINK adapter profiles 10 and 35, in wire order. OpenRGB lists a
// different 5000T LED count. Only split the explicitly selected 204-LED profile.
type Section = (&'static str, &'static str, usize);
const STRIPS_5000T: &[Section] = &[
    ("top-left", "5000T top left", 32),
    ("front-left", "5000T front left", 38),
    ("bottom-left", "5000T bottom left", 32),
    ("bottom-right", "5000T bottom right", 32),
    ("front-right", "5000T front right", 38),
    ("top-right", "5000T top right", 32),
];
const PANELS_9000D: &[Section] = &[("logo", "9000D logo", 4), ("io", "9000D I/O panel", 18)];

fn sections(item: &Item, saved: &Options, options: &mut Vec<DeviceOption>) -> &'static [Section] {
    if item.model.role != Role::Adapter {
        return &[];
    }
    let Some(OptionValue::Choice(choice)) = saved.get(&format!("{}.lights", item.key)) else { return &[] };
    let (name, layout) = match choice.as_str() {
        "5000t.1" => ("Control the six strips separately", STRIPS_5000T),
        "9000d.1" => ("Control the logo and I/O panel separately", PANELS_9000D),
        _ => return &[],
    };
    // Preserve existing whole-case effects and zone IDs until the user opts in.
    let id = format!("{}.zones", item.key);
    let separate = saved.get(&id) == Some(&OptionValue::Switch(true));
    options.push(DeviceOption {
        id,
        name: name.into(),
        group: format!("{} on channel {}", item.model.name, item.index),
        kind: OptionKind::Switch,
        value: OptionValue::Switch(separate),
        usual: OptionValue::Switch(false),
        is_kept: false,
        reopens: true,
    });
    if separate { layout } else { &[] }
}

pub(super) struct Lighting {
    pub zones: Vec<LedZone>,
    pub count: usize,
    pub options: Vec<DeviceOption>,
    dark: Vec<std::ops::Range<usize>>,
    brightness: u16,
}

fn power(max: u16) -> u16 {
    match max {
        443.. => 10,
        341.. => 33,
        239.. => 66,
        _ => 100,
    }
}

struct Change {
    index: usize,
    commands: Vec<u8>,
    leds: u16,
}

fn configure(item: &mut Item, saved: &Options, options: &mut Vec<DeviceOption>) -> Option<Change> {
    let (kind, usual, name) = if item.model.role == Role::Duo {
        (OptionKind::Number { min: 0, max: 50, step: 1, unit: "LEDs".into() }, OptionValue::Number(0), "LED count (0 for automatic)")
    } else {
        let mut choices = vec![
            Choice { id: "auto".into(), name: "Leave as configured (no hub lighting control)".into() },
            Choice { id: "none".into(), name: "Nothing".into() },
        ];
        for &(id, name, _, max, _) in ADAPTERS {
            for qty in 1..=max {
                choices.push(Choice { id: format!("{id}.{qty}"), name: format!("{qty} × {name}") });
            }
        }
        (OptionKind::Choice(choices), OptionValue::Choice("auto".into()), "Connected lights")
    };
    let id = format!("{}.lights", item.key);
    let chosen = saved.get(&id).filter(|v| kind.fits(v));
    options.push(DeviceOption {
        id,
        name: name.into(),
        group: format!("{} on channel {}", item.name, item.index),
        kind,
        value: chosen.cloned().unwrap_or_else(|| usual.clone()),
        usual,
        is_kept: true,
        reopens: true,
    });
    let (commands, leds) = match chosen? {
        OptionValue::Number(0) => (vec![0], item.leds),
        OptionValue::Number(n) => (vec![1], u16::try_from(*n).ok()?),
        OptionValue::Choice(value) if value == "none" => (vec![], 0),
        OptionValue::Choice(value) => {
            let (id, qty) = value.split_once('.')?;
            let qty = qty.parse::<u8>().ok()?;
            let &(_, name, count, max, code) = ADAPTERS.iter().find(|d| d.0 == id)?;
            if !(1..=max).contains(&qty) {
                return None;
            }
            item.name = format!("{qty} × {name}");
            (vec![code], count * u16::from(qty))
        }
        _ => return None,
    };
    item.leds = leds;
    Some(Change { index: usize::from(item.index), commands, leds })
}

impl Lighting {
    pub fn new(chain: &mut Chain, call: &mut Call<'_>, saved: &Options) -> DeviceResult<Self> {
        let mut options = chain.port_options(saved);
        let changes: Vec<_> = chain
            .items
            .iter_mut()
            .filter(|i| matches!(i.model.role, Role::Adapter | Role::Duo))
            .filter_map(|i| configure(i, saved, &mut options))
            .collect();
        // An unconfigured adapter might already drive a large strip. Its count is absent from the
        // inventory. Until identified, do not shift neighbours' pixels or undercount the power draw.
        let unknown =
            chain.items.iter().any(|item| item.model.role == Role::Adapter && !changes.iter().any(|c| c.index == usize::from(item.index)));
        if !changes.is_empty() {
            let count = usize::from(chain.max_index()) + 1;
            call.configure_ports(count, true, |ports| {
                for change in changes {
                    let port = ports.get_mut(change.index).ok_or_else(|| DeviceError::bad_reply("Missing LINK adapter port."))?;
                    port.commands = change.commands;
                    port.leds = change.leds;
                }
                Ok(())
            })?;
        }
        let mut zones = Vec::new();
        let mut dark = Vec::new();
        let mut ports = [0u16; 2];
        let mut offset = 0;
        let second = if chain.old { 7 } else { 13 };
        for item in &chain.items {
            if item.leds == 0 {
                continue;
            }
            let count = usize::from(item.leds);
            // At most 24 devices, each with at most 255 LEDs plus a 24 LED cover.
            ports[usize::from(item.index >= second)] += item.leds;
            if item.lcd {
                dark.push(offset + 16..offset + 20);
            }
            let parts = sections(item, saved, &mut options);
            if !parts.is_empty() {
                for &(id, name, count) in parts {
                    zones.push(LedZone {
                        id: format!("{}-{id}", item.key),
                        name: name.into(),
                        shape: LedShape::Strip,
                        offset,
                        count,
                        places: vec![],
                    });
                    offset += count;
                }
                continue;
            }
            let shape = if matches!(item.model.role, Role::Adapter | Role::Duo | Role::Lights) { LedShape::Strip } else { LedShape::Ring };
            zones.push(LedZone { id: item.key.clone(), name: item.name.clone(), shape, offset, count, places: vec![] });
            offset += count;
        }
        if unknown {
            zones.clear();
            offset = 0;
        }
        Ok(Self { zones, count: offset, dark, brightness: power(ports[0].max(ports[1])), options })
    }
    pub fn encode(&self, frame: &[Rgb]) -> DeviceResult<Vec<u8>> {
        if frame.len() != self.count {
            return Err(DeviceError::not_allowed("The number of colours must match the LINK LEDs."));
        }
        let mut data = Vec::with_capacity(self.count * 3);
        for (i, rgb) in frame.iter().enumerate() {
            if self.dark.iter().any(|r| r.contains(&i)) {
                data.extend([0; 3]);
            } else {
                data.extend([rgb.r, rgb.g, rgb.b].map(|v| (u16::from(v) * self.brightness / 100) as u8));
            }
        }
        Ok(data)
    }
}

#[test]
fn every_power_threshold() {
    for (n, p) in [(238, 100), (239, 66), (340, 66), (341, 33), (442, 33), (443, 10)] {
        assert_eq!(power(n), p);
    }
}
