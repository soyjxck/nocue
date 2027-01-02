// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub src/devices/lsh/lsh.go UpdateLinkAdapter, SetCommanderDuoOverride, setupPortProtection,
// setDeviceProtection, setupOpenRGBController, pumpInnerLedPosition, writeColor and
// database/external/linkadapter.json (GPL-3.0-or-later).
// OpenRGB Controllers/CorsairICueLinkController/CorsairICueLinkProtocol.h (GPL-2.0-or-later), case model hints only.
use crate::{
    catalog::Role,
    chain::{Chain, Item},
    time_warp::{Applied, TimeWarp},
};
use nocue_bragi::{Call, File, Port};
use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult, Fault, LedShape, LedZone},
    option::{Choice, DeviceOption, OptionKind, OptionValue, Options},
};
use nocue_custody::Situation;
use std::{
    collections::HashMap,
    io::Write,
    sync::{Mutex, MutexGuard, PoisonError},
};

// Option id, name, LEDs per piece, largest supported set, command.
const ADAPTERS: &[(&str, &str, u16, u8, u8)] = &[
    ("ls350", "LS350 Aurora", 40, 5, 1),
    ("ls430", "LS430 Aurora", 49, 4, 1),
    ("5000t", "5000T RGB case (204 LEDs)", 204, 1, 28),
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
const QX: &[Section] = &[
    ("front-outer", "QX front outer ring", 12),
    ("back-outer", "QX back outer ring", 12),
    ("front-inner", "QX front inner ring", 6),
    ("back-inner", "QX back inner ring", 4),
];
const LX: &[Section] = &[("outer", "LX outer ring", 12), ("inner", "LX inner ring", 6)];

fn switch(item: &Item, suffix: &str, name: &str, saved: &Options, options: &mut Vec<DeviceOption>) -> bool {
    let id = format!("{}.{suffix}", item.key);
    let selected = saved.get(&id) == Some(&OptionValue::Switch(true));
    options.push(DeviceOption {
        id,
        name: name.into(),
        group: format!("{} on channel {}", item.model.name, item.index),
        kind: OptionKind::Switch,
        value: OptionValue::Switch(selected),
        usual: OptionValue::Switch(false),
        is_kept: false,
        reopens: true,
    });
    selected
}

#[derive(Clone, Copy)]
struct Kit {
    id: &'static str,
    name: &'static str,
    leds: u16,
    qty: u8,
    code: u8,
}

impl Kit {
    fn parse(choice: &str) -> Option<Self> {
        let (id, qty) = choice.split_once('.')?;
        let qty = qty.parse::<u8>().ok()?;
        let &(id, name, leds, max, code) = ADAPTERS.iter().find(|d| d.0 == id)?;
        (1..=max).contains(&qty).then_some(Self { id, name, leds, qty, code })
    }
}

fn zones(item: &Item, kit: Option<Kit>, saved: &Options, options: &mut Vec<DeviceOption>, offset: usize, out: &mut Vec<LedZone>) {
    let mut next = offset;
    let mut add = |id, name, shape, count| {
        out.push(LedZone { id, name, shape, count, offset: next, places: vec![] });
        next += count;
    };
    // Preserve whole-device effects and zone IDs until the user opts in.
    let mut separate = |name| switch(item, "zones", name, saved, options);
    let mut shape = if matches!(item.model.role, Role::Adapter | Role::Duo | Role::Lights) { LedShape::Strip } else { LedShape::Ring };
    let sections = match (item.model.kind, kit) {
        (1, _) if separate("Control each ring separately") => QX,
        (2, _) if separate("Control each ring separately") => LX,
        (_, Some(Kit { id: "5000t", .. })) if separate("Control the six strips separately") => STRIPS_5000T,
        (_, Some(Kit { id: "9000d", .. })) if separate("Control the logo and I/O panel separately") => PANELS_9000D,
        (_, Some(Kit { id: "lc100", .. })) if separate("Control each triangle separately") => {
            for n in 1..=9 {
                add(format!("{}-triangle-{n}", item.key), format!("LC100 triangle {n}"), LedShape::Ring, 9);
            }
            return;
        }
        (_, Some(kit)) => {
            let fan = matches!(kit.id, "qx" | "ll" | "eight");
            let label = if fan { "Control each fan separately" } else { "Control each strip separately" };
            if kit.qty > 1 && separate(label) {
                for n in 1..=kit.qty {
                    let shape = if fan { LedShape::Ring } else { LedShape::Strip };
                    add(format!("{}-{}-{n}", item.key, kit.id), format!("{} {n}", kit.name), shape, usize::from(kit.leds));
                }
                return;
            }
            if kit.qty == 1 && fan {
                shape = LedShape::Ring;
            }
            &[]
        }
        _ => &[],
    };
    if sections.is_empty() {
        add(item.key.clone(), item.name.clone(), shape, usize::from(item.leds));
    } else {
        for &(id, name, count) in sections {
            add(format!("{}-{id}", item.key), name.into(), shape, count);
        }
    }
}

pub(super) struct Lighting {
    pub zones: Vec<LedZone>,
    pub count: usize,
    options: Vec<DeviceOption>,
    warp: Mutex<TimeWarp>,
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
    port: Port,
    kit: Option<Kit>,
    check_only: bool,
}

fn configure(item: &mut Item, saved: &Options, options: &mut Vec<DeviceOption>) -> Option<Change> {
    let (kind, usual, name) = if item.model.role == Role::Duo {
        (OptionKind::Number { min: 0, max: 50, step: 1, unit: "LEDs".into() }, OptionValue::Number(0), "LED count (0 for automatic)")
    } else {
        let auto = if matches!(item.variant, 1 | 2) { "Leave as configured" } else { "Leave as configured (no hub lighting control)" };
        let mut choices = vec![Choice { id: "auto".into(), name: auto.into() }, Choice { id: "none".into(), name: "Nothing".into() }];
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
    let index = usize::from(item.index);
    let mut change = Change { index, port: Port { commands: vec![], leds: 0 }, kit: None, check_only: false };
    match chosen {
        Some(OptionValue::Number(0)) => change.port = Port { commands: vec![0], leds: item.leds },
        Some(OptionValue::Number(n)) => change.port = Port { commands: vec![1], leds: u16::try_from(*n).ok()? },
        Some(OptionValue::Choice(value)) if value == "none" => {}
        Some(OptionValue::Choice(value)) if value != "auto" => change.kit = Some(Kit::parse(value)?),
        _ if item.model.role == Role::Adapter => {
            // A case hint can offer a read-only check. It never authorises changing a port.
            let (choice, name) = match item.variant {
                1 => ("9000d.1", "Use the existing 9000D layout if it matches"),
                2 => ("5000t.1", "Use the existing 204-LED 5000T layout if it matches"),
                _ => return None,
            };
            if !switch(item, "case", name, saved, options) {
                return None;
            }
            change.check_only = true;
            change.kit = Some(Kit::parse(choice)?);
        }
        _ => return None,
    }
    if let Some(kit) = change.kit {
        item.name = format!("{} × {}", kit.qty, kit.name);
        change.port = Port { commands: vec![kit.code], leds: kit.leds * u16::from(kit.qty) };
    }
    item.leds = change.port.leds;
    Some(change)
}

pub(super) fn optional<T>(result: DeviceResult<T>) -> DeviceResult<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if matches!(e.fault, Fault::BadReply | Fault::Timeout) => {
            let _ = writeln!(std::io::stderr(), "LINK lighting information unavailable. {e}");
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

type Layout = Vec<(usize, Port)>;

/// The last unconfirmed request on each hub. Custody serializes opens of a given hub.
#[derive(Default)]
pub(super) struct Refused(Mutex<HashMap<String, Layout>>);

impl Refused {
    fn configure(&self, hub: &str, changes: &[Change], count: usize, call: &mut Call<'_>) -> DeviceResult<bool> {
        let wanted: Layout = changes.iter().filter(|c| !c.check_only).map(|c| (c.index, c.port.clone())).collect();
        let writable = !wanted.is_empty();
        let refused = self.0.lock().unwrap_or_else(PoisonError::into_inner).get(hub) == Some(&wanted);
        let mut expected = Vec::new();
        let mut matches = true;
        let changed = call.configure_ports(count, true, |ports| {
            for change in changes {
                let port = ports.get_mut(change.index).ok_or_else(|| DeviceError::bad_reply("Missing LINK adapter port."))?;
                if change.check_only || refused {
                    matches &= *port == change.port;
                } else {
                    port.clone_from(&change.port);
                }
            }
            expected = ports.to_vec();
            Ok(())
        });
        // An interrupted or refused write may already have reached persistent memory.
        // Until verified, future opens with this layout can only read it back.
        if !expected.is_empty() && writable && !refused && !matches!(changed, Ok(false)) {
            self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(hub.to_owned(), wanted);
        }
        if changed? {
            call.configure_ports(count, true, |ports| {
                if ports != expected {
                    return Err(DeviceError::bad_reply("The LINK hub did not confirm the lighting layout."));
                }
                Ok(())
            })?;
        }
        // A matching read-only case hint says nothing about an earlier rejected table.
        if matches && writable {
            self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(hub);
        }
        Ok(matches)
    }
}

impl Lighting {
    pub fn new(chain: &mut Chain, call: &mut Call<'_>, situation: &Situation<'_>, known: bool, refused: &Refused) -> DeviceResult<Self> {
        let saved = situation.options;
        let mut options = chain.port_options(saved);
        let changes: Vec<_> = chain
            .items
            .iter_mut()
            .filter(|i| matches!(i.model.role, Role::Adapter | Role::Duo))
            .filter_map(|i| configure(i, saved, &mut options))
            .collect();
        // An unconfigured adapter might already drive a large strip. Its count is absent from the
        // inventory. Until identified, do not shift neighbours' pixels or undercount the power draw.
        let mut unknown = !known
            || chain
                .items
                .iter()
                .any(|item| item.model.role == Role::Adapter && !changes.iter().any(|c| c.index == usize::from(item.index)));
        if known && !changes.is_empty() {
            // Adapter settings follow the device, but the hub stores them by slot.
            chain.verify(&call.discover(File::DEVICES)?)?;
            let count = usize::from(chain.max_index()) + 1;
            unknown |= !optional(refused.configure(situation.id, &changes, count, call))?.unwrap_or(false);
        }
        let mut layout = Vec::new();
        let mut fan_options = Vec::new();
        let mut warp = TimeWarp::default();
        let mut dark = Vec::new();
        let mut ports = [0u16; 2];
        let mut offset = 0;
        let second = if chain.old { 7 } else { 13 };
        for item in chain.items.iter().filter(|_| !unknown) {
            if item.leds == 0 {
                continue;
            }
            let count = usize::from(item.leds);
            // At most 24 devices, each with at most 255 LEDs plus a 24 LED cover.
            ports[usize::from(item.index >= second)] += item.leds;
            if item.lcd {
                dark.push(offset + 16..offset + 20);
            }
            let group = if item.model.role == Role::Adapter { &mut options } else { &mut fan_options };
            let kit = changes.iter().find(|c| c.index == usize::from(item.index)).and_then(|c| c.kit);
            zones(item, kit, saved, group, offset, &mut layout);
            warp.add(item, offset..offset + count, saved);
            offset += count;
        }
        options.extend(fan_options);
        Ok(Self { zones: layout, count: offset, dark, brightness: power(ports[0].max(ports[1])), options, warp: Mutex::new(warp) })
    }
    fn warp(&self) -> MutexGuard<'_, TimeWarp> {
        self.warp.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn options(&self) -> Vec<DeviceOption> {
        let mut options = self.options.clone();
        options.extend(self.warp().options());
        options
    }
    pub fn change(&self, id: &str, value: &OptionValue) -> DeviceResult<()> {
        self.warp().change(id, value)
    }
    pub fn encode(&self, frame: &[Rgb], applied: &Applied) -> (Vec<u8>, Option<Vec<u8>>) {
        let warp = self.warp();
        let pending = warp.pending(applied);
        let frame = warp.paint(frame);
        drop(warp);
        let mut data = Vec::with_capacity(self.count * 3);
        for (i, rgb) in frame.iter().enumerate() {
            if self.dark.iter().any(|r| r.contains(&i)) {
                data.extend([0; 3]);
            } else {
                data.extend([rgb.r, rgb.g, rgb.b].map(|v| (u16::from(v) * self.brightness / 100) as u8));
            }
        }
        (data, pending)
    }
}

#[test]
fn every_power_threshold() {
    for (n, p) in [(238, 100), (239, 66), (340, 66), (341, 33), (442, 33), (443, 10)] {
        assert_eq!(power(n), p);
    }
}
