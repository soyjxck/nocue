// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub database/external/{lnpro,cpro}.json, src/devices/{lncore,lnpro,cpro,lt100}/*.go,
// Nikola Jurkovic, GPL-3.0-or-later. No device discovery commands are needed to apply these settings.
use nocue_core::{
    device::{LedShape, LedZone},
    option::{Choice, DeviceOption, OptionKind, OptionValue, Options},
};

use crate::models::Product;

struct Kind {
    id: &'static str,
    name: &'static str,
    shape: LedShape,
    leds: usize,
    max: u8,
}

const fn kind(id: &'static str, name: &'static str, shape: LedShape, leds: usize, max: u8) -> Kind {
    Kind { id, name, shape, leds, max }
}

const FANS: &[Kind] = &[
    kind("hd", "HD RGB fan", LedShape::Ring, 12, 6),
    kind("ll", "LL RGB fan", LedShape::Ring, 16, 6),
    kind("ml", "ML PRO RGB fan", LedShape::Ring, 4, 6),
    kind("ql", "QL RGB fan", LedShape::Ring, 34, 6),
    kind("8led", "8-LED fan (SP PRO, AF ELITE)", LedShape::Ring, 8, 6),
    kind("sp", "SP RGB fan (1 LED)", LedShape::Dot, 1, 6),
];

const LS100: &[Kind] = &[
    kind("ls100-250", "LS100 strip (250 mm)", LedShape::Strip, 15, 9),
    kind("ls100-350", "LS100 strip (350 mm)", LedShape::Strip, 21, 6),
    kind("ls100-450", "LS100 strip (450 mm)", LedShape::Strip, 27, 5),
    kind("ls100-1400", "LS100 strip (1.4 m)", LedShape::Strip, 84, 1),
];

const TOWER: Kind = kind("lt100", "LT100 tower", LedShape::Strip, 27, 4);
const ACCESSORIES: &[Kind] = &[
    kind("strip", "RGB LED strip", LedShape::Strip, 10, 6),
    kind("ls350", "LS350 Aurora strip", LedShape::Strip, 40, 5),
    kind("ls430", "LS430 Aurora strip", LedShape::Strip, 49, 4),
    // cpro.json says ten, lnpro.json and the 81-LED kit with nine triangles agree on nine.
    kind("lc100", "LC100 triangle", LedShape::Ring, 9, 9),
    kind("xd7", "XD7 pump and reservoir", LedShape::Ring, 36, 1),
    kind("xd5", "XD5 pump and reservoir", LedShape::Ring, 10, 1),
    kind("xd3", "XD3 pump and reservoir", LedShape::Ring, 16, 1),
    kind("xc7", "XC7 or XC9 CPU block", LedShape::Ring, 16, 1),
    kind("xc5", "XC5 PRO or XC8 PRO CPU block", LedShape::Ring, 8, 1),
    kind("gpu", "GPU block", LedShape::Strip, 16, 1),
];

// Corsair's SPEC-OMEGA RGB launch specification lists a 30-LED strip in the front fascia.
const FRONT: Kind = kind("spec-omega", "SPEC-OMEGA front strip", LedShape::Strip, 30, 1);

fn kinds(model: &Product) -> Vec<&'static Kind> {
    match model.pid {
        0x0c1a => FANS.iter().collect(),
        0x0c1e => LS100.iter().collect(),
        0x0c23 => vec![&TOWER],
        _ => {
            let mut kinds: Vec<_> = FANS.iter().chain(ACCESSORIES).chain(LS100).chain([&TOWER]).collect();
            if model.pid == 0x1d04 {
                kinds.push(&FRONT);
            }
            kinds
        }
    }
}

#[derive(Default)]
pub(super) struct Layout {
    pub options: Vec<DeviceOption>,
    pub zones: Vec<LedZone>,
    pub count: usize,
    pub ports: [usize; 2],
}

impl Layout {
    pub fn new(model: &Product, options: &Options) -> Self {
        let mut layout = Self::default();
        let kinds = kinds(model);
        // liquidctl bounds each channel at 204. OpenLinkHub's UpdateExternalHubDeviceAmount also
        // caps both channels together at 204 for the Node PRO, 408 for Commander PRO.
        let budget: usize = match model.pid {
            0x0c23 => 108,
            _ if model.fans => 408,
            _ => 204,
        };
        for port in 1..=model.ports {
            let group = format!("RGB port {port}");
            let id = format!("port{port}.kind");
            let selected = match options.get(&id) {
                Some(OptionValue::Choice(key)) => kinds.iter().copied().find(|k| k.id == key),
                _ => None,
            };
            let mut choices = vec![Choice { id: "none".into(), name: "Nothing connected".into() }];
            choices.extend(kinds.iter().map(|k| Choice { id: k.id.into(), name: k.name.into() }));
            layout.options.push(DeviceOption {
                id,
                name: "Connected device".into(),
                group: group.clone(),
                kind: OptionKind::Choice(choices),
                value: OptionValue::Choice(selected.map_or("none", |k| k.id).into()),
                usual: OptionValue::Choice("none".into()),
                is_kept: false,
                reopens: true,
            });

            let id = format!("port{port}.count");
            let available = budget.saturating_sub(layout.count).min(204);
            let max = selected.map_or_else(|| kinds.iter().map(|k| k.max).max().unwrap_or(0), |k| k.max.min((available / k.leds) as u8));
            let kind = OptionKind::Number { min: 0, max: i32::from(max), step: 1, unit: String::new() };
            let count = match options.get(&id).filter(|v| kind.fits(v)) {
                Some(OptionValue::Number(n)) => *n,
                _ => 0,
            };
            layout.options.push(DeviceOption {
                id,
                name: "Number connected".into(),
                group,
                kind,
                value: OptionValue::Number(count),
                usual: OptionValue::Number(0),
                is_kept: false,
                reopens: true,
            });
            let Some(item) = selected else { continue };
            for number in 1..=count {
                layout.zones.push(LedZone {
                    id: format!("port{port}.{number}"),
                    name: format!("Port {port}, {} {number}", item.name),
                    shape: item.shape,
                    offset: layout.count,
                    count: item.leds,
                    places: Vec::new(),
                });
                layout.count += item.leds;
                layout.ports[usize::from(port - 1)] += item.leds;
            }
        }
        layout
    }
}
