// SPDX-License-Identifier: GPL-3.0-or-later
//! The browser can send temporary colours to the same eligible zones as OpenRGB.
//! Validate every zone and the aggregate size before sending the first request.
use nocue_core::{
    color::Rgb,
    config::NoCueConfig,
    device::LedZone,
    ipc::Request,
    state::{DeviceState, SystemState},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
};

pub(super) const MAX_BYTES: usize = 128 * 1024;

fn zones(s: &SystemState) -> impl Iterator<Item = (String, &DeviceState, &LedZone)> {
    s.devices
        .iter()
        .filter(|d| d.connected && !d.needs_consent && d.id.len() <= 256)
        .flat_map(|d| {
            d.zones.iter().filter(|z| (1..=4096).contains(&z.count) && z.id.len() <= 256).map(move |z| {
                // Include the length so a saved layout cannot silently target a replacement strip.
                let mut key = DefaultHasher::new();
                (&d.id, &z.id, z.count).hash(&mut key);
                (format!("z{:016x}", key.finish()), d, z)
            })
        })
        .take(256)
}

pub(super) fn layout(s: &SystemState, cfg: &NoCueConfig) -> Value {
    let entries = zones(s).map(|(id, d, z)| json!({"id":id,"name":format!("{} / {}",d.name,z.name),"leds":z.count})).collect::<Vec<_>>();
    json!({"zones":entries,"lights":cfg.lighting.enabled,"brightness":cfg.lighting.brightness})
}

pub(super) fn decode(s: &SystemState, body: &[u8]) -> Option<Vec<Request>> {
    if body.len() > MAX_BYTES {
        return None;
    }
    let doc: Value = serde_json::from_slice(body).ok()?;
    let rows = doc.get("zones")?.as_array()?;
    if doc.as_object()?.len() != 1 || !(1..=64).contains(&rows.len()) {
        return None;
    }
    let mut found = BTreeMap::new();
    for (key, d, z) in zones(s) {
        if found.insert(key, (d, z)).is_some() {
            return None;
        }
    }
    let mut left = 16384usize;
    let mut batch = Vec::with_capacity(rows.len());
    for row in rows {
        if row.as_object()?.len() != 2 {
            return None;
        }
        let (d, z) = found.remove(row.get("id")?.as_str()?)?;
        let rgb = row.get("rgb")?.as_str()?;
        left = left.checked_sub(z.count)?;
        if rgb.len() != 6 * z.count || !rgb.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut pixels = Vec::with_capacity(z.count);
        for hex in rgb.as_bytes().as_chunks::<6>().0 {
            let n = u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
            pixels.push(Rgb::new((n >> 16) as u8, (n >> 8) as u8, n as u8));
        }
        batch.push(Request::StreamZone { device_id: d.id.clone(), zone: z.id.clone(), pixels });
    }
    Some(batch)
}
