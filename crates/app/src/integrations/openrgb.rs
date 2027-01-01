// SPDX-License-Identifier: GPL-3.0-or-later
// OpenRGB SDK framing and Direct mode layout from OpenLinkHub,
// src/openrgb/openrgb.go and src/common/common.go (GPL-3.0-or-later).
// OpenRGB Documentation/OpenRGBSDK.md (GPL-2.0-or-later), indexed device list notifications.
// Never silently move a stream to a different device when a USB port disappears.
mod modes;

use super::Connection;
use modes::{Mode, Modes};
use nocue_core::{color::Rgb, ipc::Request, state::SystemState};
use nocue_engine::public::controls::live_zones;
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const VERSION: u32 = 5;
pub(super) const MAX_CLIENTS: usize = 4;

type ZoneKey = (String, String);

/// Sessions enumerate independently. A controller index is only meaningful to its
/// client, so arbitrate by actual device and zone. Never hold this lock during IPC.
#[derive(Default)]
pub(super) struct Streams(Arc<Mutex<BTreeSet<ZoneKey>>>);

struct Claim {
    streams: Arc<Mutex<BTreeSet<ZoneKey>>>,
    key: ZoneKey,
}

impl Streams {
    fn acquire(&self, device: &str, zone: &str) -> Option<Claim> {
        let key = (device.to_owned(), zone.to_owned());
        self.0.lock().ok()?.insert(key.clone()).then(|| Claim { streams: self.0.clone(), key })
    }
}

// Also releases on a malformed packet, a hotplug list reset or a disconnected client.
impl Drop for Claim {
    fn drop(&mut self) {
        if let Ok(mut streams) = self.streams.lock() {
            streams.remove(&self.key);
        }
    }
}

struct Zone {
    claim: Option<Claim>,
    id: String,
    zone: String,
    label: String,
    pixels: Vec<Rgb>,
    modes: Modes,
    described: bool,
    last: Option<Instant>,
    dirty: bool,
}

fn zones(state: &SystemState, described: bool) -> Vec<Zone> {
    live_zones(state)
        .map(|(_, d, z)| Zone {
            claim: None,
            id: d.id.clone(),
            zone: z.id.clone(),
            label: format!("{} / {}", d.name, z.name),
            pixels: vec![Rgb::BLACK; z.count],
            modes: Modes::default(),
            described,
            last: None,
            dirty: false,
        })
        .collect()
}

struct Controllers {
    list: Vec<Zone>,
    checked: Option<Instant>,
    waiting_for_count: bool,
}

impl Controllers {
    fn check(&mut self, cx: &Connection, stream: &mut impl Write) -> io::Result<()> {
        let snapshot = cx.snapshot();
        let state = snapshot.current().ok_or(io::ErrorKind::NotConnected)?;
        let seen = snapshot.state.as_ref().map(|(when, _)| *when);
        if self.waiting_for_count || seen == self.checked {
            return Ok(());
        }
        self.checked = seen;
        let before = self.list.iter().map(|z| (&z.id, &z.zone, z.pixels.len()));
        let now = live_zones(state).map(|(_, d, z)| (&d.id, &z.id, z.count));
        if !before.eq(now) {
            // Drop the old pixels and keepalives before notifying. The client
            // must request the new count and each new description before use.
            self.list.clear();
            self.waiting_for_count = true;
            stream.write_all(b"ORGB\0\0\0\0\x64\0\0\0\0\0\0\0")?;
        }
        Ok(())
    }

    fn count(&mut self, cx: &Connection) -> io::Result<u32> {
        if self.waiting_for_count {
            self.list = zones(cx.snapshot().current().ok_or(io::ErrorKind::NotConnected)?, false);
            self.waiting_for_count = false;
            self.checked = None;
        }
        Ok(self.list.len() as u32)
    }
}

fn word(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

fn string(out: &mut Vec<u8>, name: &str) {
    let s: String = name.chars().filter(|c| !c.is_control()).take(150).collect();
    out.extend(((s.len() + 1) as u16).to_le_bytes());
    out.extend(s.as_bytes());
    out.push(0);
}

impl Zone {
    fn description(&self, index: u32, version: u32) -> Vec<u8> {
        let mut out = vec![0; 4];
        out.extend(4u32.to_le_bytes()); // LED strip
        string(&mut out, &self.label);
        if version >= 1 {
            string(&mut out, "Corsair");
        }
        for s in ["noCUE lighting zone", env!("CARGO_PKG_VERSION"), &format!("nocue-{index}"), "noCUE"] {
            string(&mut out, s);
        }
        self.modes.describe(&mut out, version);
        out.extend(1u16.to_le_bytes());
        string(&mut out, &self.label);
        out.extend(1u32.to_le_bytes());
        let count = self.pixels.len() as u16;
        for _ in 0..3 {
            out.extend(u32::from(count).to_le_bytes());
        }
        out.extend(0u16.to_le_bytes());
        if version >= 4 {
            out.extend(0u16.to_le_bytes());
        }
        if version >= 5 {
            out.extend(0u32.to_le_bytes()); // no zone flags
        }
        out.extend(count.to_le_bytes());
        for i in 0..count {
            string(&mut out, &format!("LED {}", i + 1));
            out.extend(u32::from(i).to_le_bytes());
        }
        out.extend(count.to_le_bytes());
        for c in &self.pixels {
            out.extend([c.r, c.g, c.b, 0]);
        }
        if version >= 5 {
            out.extend(0u16.to_le_bytes()); // no alternative LED names
            out.extend(0u32.to_le_bytes()); // no controller flags
        }
        let size = out.len() as u32;
        out[..4].copy_from_slice(&size.to_le_bytes());
        out
    }

    fn update(&mut self, opcode: u32, data: &[u8]) -> Option<()> {
        if opcode == 1052 {
            let index = word(data)? as usize;
            let [r, g, b, _] = data.get(4..)? else { return None };
            *self.pixels.get_mut(index)? = Rgb::new(*r, *g, *b);
        } else {
            if word(data)? as usize != data.len() {
                return None;
            }
            let start = match opcode {
                1050 => 4,
                1051 if word(data.get(4..)?)? == 0 => 8,
                _ => return None,
            };
            let count = u16::from_le_bytes(data.get(start..start + 2)?.try_into().ok()?);
            let colors = data.get(start + 2..)?;
            if usize::from(count) != self.pixels.len() || colors.len() != usize::from(count) * 4 {
                return None;
            }
            for (dst, rgba) in self.pixels.iter_mut().zip(colors.as_chunks::<4>().0) {
                *dst = Rgb::new(rgba[0], rgba[1], rgba[2]);
            }
        }
        self.modes.active = Mode::Direct;
        self.dirty = true;
        Some(())
    }

    fn mode(&mut self, next: Modes) {
        self.modes = next;
        match next.active {
            Mode::Saved => {
                // Let the service expire this stream. Never send a saved setting over the SDK.
                // Keep the send timestamp so alternating modes cannot bypass the frame limit.
                self.dirty = false;
                self.claim = None;
            }
            Mode::Static => self.dirty = true,
            Mode::Direct => self.dirty |= self.last.is_some(),
        }
    }

    fn flush(&mut self, cx: &Connection) -> io::Result<()> {
        if self.modes.active == Mode::Saved || (!self.dirty && self.last.is_none()) {
            return Ok(());
        }
        let interval = if self.dirty { Duration::from_millis(32) } else { Duration::from_secs(1) };
        if self.last.is_some_and(|when| when.elapsed() < interval) {
            return Ok(());
        }
        let snapshot = cx.snapshot();
        let current = snapshot.current().ok_or(io::ErrorKind::NotConnected)?;
        let eligible = current.devices.iter().any(|d| {
            d.id == self.id
                && d.connected
                && !d.needs_consent
                && d.problem.is_none()
                && d.zones.iter().any(|z| z.id == self.zone && z.count == self.pixels.len())
        });
        if cx.stopped() || !eligible {
            return Err(io::ErrorKind::NotConnected.into());
        }
        if self.claim.is_none() {
            self.claim = cx.streams.acquire(&self.id, &self.zone);
            if self.claim.is_none() {
                // Another client owns this zone. Never replay a rejected frame, even
                // as part of a later single-LED update after that client disconnects.
                self.pixels.fill(Rgb::BLACK);
                self.dirty = false;
                self.last = None;
                self.modes = Modes::default();
                return Ok(());
            }
        }
        let pixels = match self.modes.active {
            Mode::Direct => self.pixels.clone(),
            Mode::Static => vec![self.modes.color.scale(f64::from(self.modes.brightness) / 100.0); self.pixels.len()],
            Mode::Saved => return Ok(()),
        };
        let request = Request::StreamZone { device_id: self.id.clone(), zone: self.zone.clone(), pixels };
        cx.service.call(request, None).map_err(io::Error::other)?;
        self.last = Some(Instant::now());
        self.dirty = false;
        Ok(())
    }
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn header(data: &[u8; 16]) -> io::Result<(u32, u32, usize)> {
    let size = word(&data[12..]).ok_or_else(invalid)? as usize;
    if !data.starts_with(b"ORGB") || size > 65536 {
        return Err(invalid());
    }
    Ok((word(&data[4..]).ok_or_else(invalid)?, word(&data[8..]).ok_or_else(invalid)?, size))
}

pub(super) fn handle(cx: &Connection, stream: &mut (impl Read + Write)) -> io::Result<()> {
    let mut controllers = Controllers {
        list: zones(cx.snapshot().current().ok_or(io::ErrorKind::NotConnected)?, true),
        checked: None,
        waiting_for_count: false,
    };
    let mut version = 0;
    let mut head = [0; 16];
    while !cx.stopped() {
        if version >= 5 {
            controllers.check(cx, stream)?;
        }
        for zone in &mut controllers.list {
            zone.flush(cx)?;
        }
        let start = Instant::now();
        match stream.read(&mut head) {
            Ok(0) => return Ok(()),
            Ok(n) => cx.fill(stream, &mut head[n..], start)?,
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => continue,
            Err(e) => return Err(e),
        }
        let (index, op, n) = header(&head)?;
        let mut data = vec![0; n];
        cx.fill(stream, &mut data, start)?;
        if matches!(op, 1050..=1052 | 1100 | 1101)
            && (controllers.waiting_for_count || controllers.list.get(index as usize).is_some_and(|z| !z.described))
        {
            continue;
        }
        let response = match op {
            40 => {
                version = word(&data).unwrap_or(VERSION).min(VERSION);
                VERSION.to_le_bytes().to_vec()
            }
            0 => controllers.count(cx)?.to_le_bytes().to_vec(),
            1 => {
                version = word(&data).unwrap_or(version).min(VERSION);
                controllers
                    .list
                    .get_mut(index as usize)
                    .map(|z| {
                        z.described = true;
                        z.description(index, version)
                    })
                    .unwrap_or_default()
            }
            150 | 200 => [8u32.to_le_bytes(), 0u32.to_le_bytes()].concat(),
            1050..=1052 => {
                controllers.list.get_mut(index as usize).and_then(|z| z.update(op, &data)).ok_or_else(invalid)?;
                continue;
            }
            1100 if data.is_empty() => {
                let zone = controllers.list.get_mut(index as usize).ok_or_else(invalid)?;
                zone.mode(Modes { active: Mode::Direct, ..zone.modes });
                continue;
            }
            1101 if version >= 5 => {
                let zone = controllers.list.get_mut(index as usize).ok_or_else(invalid)?;
                zone.mode(zone.modes.update(&data).ok_or_else(invalid)?);
                continue;
            }
            _ => continue,
        };
        head[12..].copy_from_slice(&(response.len() as u32).to_le_bytes());
        stream.write_all(&head)?;
        stream.write_all(&response)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn zone() -> Zone {
        Zone {
            claim: None,
            id: "serial-secret".into(),
            zone: "ring".into(),
            label: "Ring".into(),
            pixels: vec![Rgb::BLACK; 2],
            modes: Modes::default(),
            described: true,
            last: None,
            dirty: false,
        }
    }
    #[test]
    fn separate_clients_can_own_distinct_zones_but_not_each_others_pixels() {
        let (cx, service) = super::super::tests::fixture();
        let snapshot = cx.snapshot();
        let state = snapshot.current().unwrap();
        let mut game = zones(state, true).remove(0);
        let mut editor = zones(state, true).remove(0);
        let left = [0, 0, 0, 0, 9, 8, 7, 0];
        let right = [0, 0, 0, 0, 1, 2, 3, 0];
        // Neither discovery nor an idle SDK connection takes the device.
        editor.flush(&cx).unwrap();
        game.update(1052, &left).unwrap();
        game.flush(&cx).unwrap();
        assert_eq!(service.take_asked().len(), 1);
        let other = cx.streams.acquire(&game.id, "other zone").unwrap();
        let same_name = cx.streams.acquire("other controller", &game.zone).unwrap();
        editor.update(1052, &right).unwrap();
        editor.flush(&cx).unwrap();
        assert!(service.take_asked().is_empty());
        assert!(editor.pixels.iter().all(|p| *p == Rgb::BLACK));
        game.mode(Modes { active: Mode::Saved, ..Default::default() });
        // A deferred keepalive must not take over after the first owner leaves.
        editor.flush(&cx).unwrap();
        assert!(service.take_asked().is_empty());
        editor.update(1052, &right).unwrap();
        editor.flush(&cx).unwrap();
        assert!(matches!(service.take_asked().as_slice(), [Request::StreamZone { pixels, .. }] if pixels[0] == Rgb::new(1, 2, 3)));
        drop((editor, other, same_name));
        assert!(cx.streams.0.lock().unwrap().is_empty());
    }

    #[test]
    fn simultaneous_clients_cannot_both_acquire_the_same_zone() {
        let streams = Streams::default();
        let start = std::sync::Barrier::new(MAX_CLIENTS);
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..MAX_CLIENTS)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        streams.acquire("hub", "ring")
                    })
                })
                .collect();
            let held: Vec<_> = workers.into_iter().filter_map(|w| w.join().unwrap()).collect();
            assert_eq!(held.len(), 1);
        });
        assert!(streams.acquire("hub", "ring").is_some());
    }

    #[test]
    fn controller_has_a_versioned_size_and_no_serial() {
        let zone = zone();
        for v in 0..=4 {
            let data = zone.description(0, v);
            assert_eq!(word(&data), Some(data.len() as u32));
            assert!(data.ends_with(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
            assert!(!String::from_utf8_lossy(&data).contains("secret"));
        }
        assert_eq!(zone.description(0, 4).len(), zone.description(0, 2).len() + 14);
    }
    #[test]
    fn full_zone_and_single_led_packets_are_atomic() {
        let mut z = zone();
        let mut data = vec![14, 0, 0, 0, 2, 0, 1, 2, 3, 0, 4, 5, 6, 0];
        assert_eq!(z.update(1050, &data), Some(()));
        assert_eq!(z.pixels, [Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)]);
        data.splice(0..4, [18, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(z.update(1051, &data), Some(()));
        data[4] = 1;
        assert_eq!(z.update(1051, &data), None);
        for op in 1050..=1052 {
            for i in 0..data.len() {
                assert_eq!(z.update(op, &data[..i]), None);
            }
        }
        assert_eq!(z.update(1052, &[1, 0, 0, 0, 9, 8, 7, 0]), Some(()));
        assert_eq!(z.pixels, [Rgb::new(1, 2, 3), Rgb::new(9, 8, 7)]);
    }
    #[test]
    fn headers_have_a_size_limit_and_signature() {
        let mut h = [0; 16];
        assert!(header(&h).is_err());
        h[..4].copy_from_slice(b"ORGB");
        assert_eq!(header(&h).unwrap(), (0, 0, 0));
        h[15] = 1;
        assert!(header(&h).is_err());
    }
}
