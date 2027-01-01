// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads the custom fan curves in iCUE 5's cooling\configurations file. It is XML written by the C++ library "cereal":
//! storages (one per device) / software and hardware (device memory mode) / configurations / valueN / ptr_wrapper / data.
//! A class writes its version only the first time it is used, and an object that was already written comes back as an id without data.
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read},
    path::Path,
};

use nocue_core::{
    config::{ChannelRule, CoolingProfile, CurvePoint, MAX_NAME, MAX_PROFILES, RuleKind},
    sensor::ids,
};
use roxmltree::{Document, Node, ParsingOptions};

use crate::rules::{self, HOTTEST_POINT, text};

/// iCUE's files have about 300,000 characters and 30,000 nodes.
const MAX_BYTES: u64 = 16_000_000;
const MAX_NODES: u32 = 1_000_000;

pub(crate) fn read(path: &Path, notes: &mut Vec<String>) -> Vec<CoolingProfile> {
    if !path.is_file() {
        notes.push("iCUE has no cooling settings on this account, so there were no fan curves to bring over.".into());
        return Vec::new();
    }
    match load(path) {
        Ok(xml) => parse(&xml, notes),
        Err(_) => {
            notes.push("iCUE's cooling settings could not be opened. Close iCUE and try again.".into());
            Vec::new()
        }
    }
}

/// One byte more than allowed is enough to see that there is too much.
fn load(path: &Path) -> io::Result<Vec<u8>> {
    let mut xml = Vec::new();
    File::open(path)?.take(MAX_BYTES.saturating_add(1)).read_to_end(&mut xml)?;
    Ok(xml)
}

pub(crate) fn parse(xml: &[u8], notes: &mut Vec<String>) -> Vec<CoolingProfile> {
    let mut profiles = Vec::new();
    // Document types are refused, and with them every entity that is not part of XML itself.
    let options = ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES, ..Default::default() };
    let text = str::from_utf8(xml).ok().filter(|_| xml.len() as u64 <= MAX_BYTES);
    let Some(document) = text.and_then(|text| Document::parse_with_options(text, options).ok()) else {
        notes.push("iCUE's cooling settings are damaged, so no fan curves were brought over. Start iCUE once to repair them, or set your curves up again in noCUE.".into());
        return profiles;
    };

    let root = document.root_element();
    let lists: Vec<_> = document.descendants().filter(|n| root.has_tag_name("cereal") && n.has_tag_name("configurations")).collect();
    if lists.is_empty() {
        notes.push("iCUE's cooling settings are in a format noCUE does not know, so no fan curves were brought over. Set your curves up again in noCUE.".into());
        return profiles;
    }
    let curves: Vec<_> = lists
        .iter()
        .flat_map(Node::children)
        .flat_map(|value| children(value, "ptr_wrapper"))
        .flat_map(|pointer| children(pointer, "data"))
        .collect();
    let mut own = curves.iter().filter(|curve| child(**curve, "base").is_some_and(|about| words(about, "predefined") != "true"));
    if !own.all(|curve| add(&mut profiles, *curve, notes)) {
        notes.push(format!("Only the first {MAX_PROFILES} of your curves were brought over, because noCUE has no room for more profiles."));
    }
    // A curve that is there twice would say everything twice.
    let mut said = HashSet::new();
    notes.retain(|note| said.insert(note.clone()));
    if profiles.is_empty() {
        if notes.is_empty() {
            notes.push("iCUE has no fan curves of your own. Its presets are not copied, because noCUE has built-in profiles.".into());
        }
    } else if !is_known_version(root, &curves) {
        notes.push("These curves come from a version of iCUE that noCUE was not tested with. Check their temperatures and speeds before you use them.".into());
    }
    profiles
}

/// Adds a curve, or says why not. False if there is no room for it.
fn add(profiles: &mut Vec<CoolingProfile>, curve: Node<'_, '_>, notes: &mut Vec<String>) -> bool {
    let name = child(curve, "base").map(|about| words(about, "name")).unwrap_or_default();
    let name = rules::text_or(name, MAX_NAME, "iCUE curve");
    let note = |what: &str| format!("“{name}” {what}");
    let (fans, doubt) = match fans(curve) {
        Ok(fans) => fans,
        Err(reason) => {
            notes.push(note(reason));
            return true;
        }
    };
    let (pump, pump_doubt) = pump(curve);
    let number = child(curve, "base").and_then(|about| guid(words(about, "id")));
    let number = number.unwrap_or_else(|| profiles.len().saturating_add(1).to_string());
    let profile = rules::profile(CoolingProfile { id: format!("icue-{number}"), name: name.clone(), pump, fans, ..Default::default() });
    // iCUE keeps most curves twice, once for normal use and once for device memory mode.
    if profiles.iter().any(|p| p.name == name && p.fans == profile.fans && p.pump == profile.pump) {
        return true;
    }
    if profiles.len() >= MAX_PROFILES {
        return false;
    }
    notes.extend([doubt, pump_doubt].into_iter().flatten().map(note));
    let in_device = curve.ancestors().any(|n| n.has_tag_name("hardware"));
    let name = if in_device && profiles.iter().any(|p| p.name == profile.name) {
        format!("{} (device memory)", text(&profile.name, MAX_NAME - 16))
    } else {
        profile.name.clone()
    };
    let id = unused(&profile.id, "-", |id| profiles.iter().any(|p| p.id == id));
    let name = unused(&name, " ", |name| profiles.iter().any(|p| p.name == name));
    profiles.push(CoolingProfile { id, name, ..profile });
    true
}

fn unused(wanted: &str, joint: &str, taken: impl Fn(&str) -> bool) -> String {
    let start = text(wanted, MAX_NAME - 8);
    let mut names = std::iter::once(wanted.to_owned()).chain((2..=u32::MAX).map(|n| format!("{start}{joint}{n}")));
    names.find(|name| !taken(name)).unwrap_or_default()
}

/// The rule for the fans and a doubt about it, or the reason why there is none. Both go on after the name of the curve.
///
/// iCUE keeps the points of a curve and a fixed speed side by side, whichever of them it uses. So only the mode says what is meant, and one
/// that is not known must not end up as either.
fn fans(curve: Node<'_, '_>) -> Result<(ChannelRule, Option<&'static str>), &'static str> {
    match words(curve, "fanMode") {
        "Custom" => {}
        "FixedPercentage" => {
            let percent = number(curve, "fixedPercents", 100.0);
            let percent = percent.ok_or("was left out because its fan speed could not be read. Set it up again in noCUE.")?;
            return Ok((ChannelRule { fixed_percent: percent.round() as u8, ..Default::default() }, None));
        }
        "FixedRpm" => {
            let rpm = words(curve, "fixedRpm")
                .parse::<u16>()
                .ok()
                .filter(|rpm| nocue_core::config::FAN_RPM.contains(rpm))
                .ok_or("was left out because the fan target must be between 300 and 6000 RPM.")?;
            return Ok((ChannelRule { kind: RuleKind::Rpm, target_rpm: Some(rpm), ..Default::default() }, None));
        }
        _ => return Err("was left out because noCUE does not know its fan mode. Set it up again in noCUE."),
    }
    let points = child(curve, "customModePoints").map(points).unwrap_or_default();
    if !is_curve(&points) {
        return Err("was left out because its curve could not be read. Set it up again in noCUE.");
    }
    let (sensor, sure) = sensor(words(curve, "sensorId"));
    let sensor = sensor.ok_or("was left out because it follows a sensor that noCUE cannot read. Set it up again with another sensor.")?;
    let doubt = "followed a sensor on another device. It now follows the coolant, so check its temperatures before you use it.";
    Ok((follow(sensor, points), (!sure).then_some(doubt)))
}

/// iCUE sets the pump separately, and this file does not say how. The pump only follows a curve that is plainly its own, and only if there
/// is no doubt about the sensor either.
fn pump(curve: Node<'_, '_>) -> (ChannelRule, Option<&'static str>) {
    let Some(points) = children(curve, "pumpCurve").map(points).find(|points| !points.is_empty()) else { return Default::default() };
    match sensor(words(curve, "sensorId")) {
        (Some(sensor), true) if is_curve(&points) => (follow(sensor, points), None),
        _ => {
            let doubt = "has a pump curve that could not be brought over, so its pump runs at full speed. Set the pump up again in noCUE.";
            (ChannelRule::default(), Some(doubt))
        }
    }
}

fn follow(sensor: &str, points: Vec<CurvePoint>) -> ChannelRule {
    ChannelRule { kind: RuleKind::Curve, sensor_id: sensor.into(), points, ..Default::default() }
}

fn is_curve(points: &[CurvePoint]) -> bool {
    points.iter().any(|point| point.temperature.is_finite())
}

/// A point whose speed cannot be read, or which may not even be in use, is full speed. A temperature that cannot be read becomes NaN, and
/// the rules know what to do with that.
fn points(list: Node<'_, '_>) -> Vec<CurvePoint> {
    let point = |point: Node<'_, '_>| {
        let in_use = child(point, "enabled").map_or("true", |n| n.text().unwrap_or_default().trim());
        let percent = number(point, "rpmPercents", 100.0).filter(|_| in_use == "true").unwrap_or(100.0);
        let temperature = number(point, "sensorValue", HOTTEST_POINT).unwrap_or(f64::NAN);
        (in_use != "false").then_some(CurvePoint { temperature, percent: percent.round() as u8 })
    };
    list.children().filter(Node::is_element).filter_map(point).collect()
}

/// The sensor in noCUE, and whether it is certainly the same one. An id looks like
/// "vid<6940>pid<3122>serial<...>senstype<temperature>sensindex<0>". iCUE's own sensors have made-up product numbers: 000002 is the
/// processor, 000007 the graphics card. Corsair devices have their USB product number in decimal: 3100 and 3122 are the Commander Cores
/// 0C1C and 0C32, with the coolant first and the probe second.
pub(crate) fn sensor(id: &str) -> (Option<&'static str>, bool) {
    if id.is_empty() {
        return (Some(ids::COOLANT), false);
    }
    // The value of "name<value>" at the start of the text, and what follows.
    fn part<'a>(text: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
        text.strip_prefix(name)?.strip_prefix('<')?.split_once('>').filter(|(value, _)| !value.contains('<'))
    }
    let parts = || {
        let (product, rest) = part(part(id, "vid")?.1, "pid")?;
        let (kind, rest) = part(rest.get(rest.rfind("senstype<")?..)?, "senstype")?;
        let index = if rest.is_empty() { "" } else { part(rest, "sensindex").filter(|(_, rest)| rest.is_empty())?.0 };
        Some((product, kind, index))
    };
    match parts() {
        Some(("000002", kind, _)) if kind.starts_with("Temperature") => (Some(ids::CPU_TEMPERATURE), true),
        Some(("000007", "Temperature", _)) => (Some(ids::GPU_TEMPERATURE), true),
        Some(("3100" | "3122", "temperature", "0" | "")) => (Some(ids::COOLANT), true),
        Some(("3100" | "3122", "temperature", "1")) => (Some(ids::COOLER_PROBE), true),
        Some((_, "temperature", _)) => (Some(ids::COOLANT), false),
        _ => (None, false),
    }
}

/// The file, a curve, its general part and a point, as iCUE 5 wrote them when this was made.
fn is_known_version(root: Node<'_, '_>, curves: &[Node<'_, '_>]) -> bool {
    let only = |version: &str, owner: Node<'_, '_>| {
        children(owner, "cereal_class_version").all(|v| v.text().unwrap_or_default().trim() == version)
    };
    root.children().all(|n| only("500", n))
        && curves.iter().all(|curve| {
            only("503", *curve)
                && children(*curve, "base").all(|n| only("303", n))
                && children(*curve, "customModePoints").flat_map(|list| list.children()).all(|n| only("301", n))
        })
}

/// "{0F8FAD5B-D9CB-469F-A165-70867728950E}" without everything but the digits.
fn guid(id: &str) -> Option<String> {
    let digits: String = id.chars().filter(|c| !matches!(c, '{' | '}' | '-')).collect();
    (digits.len() == 32 && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| digits.to_ascii_lowercase())
}

fn children<'a, 'd: 'a>(node: Node<'a, 'd>, name: &'static str) -> impl Iterator<Item = Node<'a, 'd>> {
    node.children().filter(move |n| n.has_tag_name(name))
}

fn child<'a, 'd: 'a>(node: Node<'a, 'd>, name: &'static str) -> Option<Node<'a, 'd>> {
    children(node, name).next()
}

/// The text of a child, or nothing.
fn words<'a, 'd: 'a>(node: Node<'a, 'd>, name: &'static str) -> &'a str {
    child(node, name).and_then(|n| n.text()).unwrap_or_default().trim()
}

/// A number from 0 to `most`. Any other is damaged.
fn number(node: Node<'_, '_>, name: &'static str, most: f64) -> Option<f64> {
    words(node, name).parse().ok().filter(|n| (0.0..=most).contains(n))
}
