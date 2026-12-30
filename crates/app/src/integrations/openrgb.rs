// SPDX-License-Identifier: GPL-3.0-or-later
// OpenRGB SDK framing and Direct mode layout from OpenLinkHub,
// src/openrgb/openrgb.go and src/common/common.go (GPL-3.0-or-later).
// A connection keeps its own controller numbering. Never silently move an
// existing stream to a different device when a USB port disappears.
use super::Connection;
use nocue_core::{color::Rgb, ipc::Request, state::SystemState};
use std::{
    io::{self, Read, Write},
    time::{Duration, Instant},
};

struct Zone {
    id: String,
    zone: String,
    label: String,
    pixels: Vec<Rgb>,
    last: Option<Instant>,
    dirty: bool,
}

fn zones(state: &SystemState) -> Vec<Zone> {
    state
        .devices
        .iter()
        .filter(|d| d.connected && !d.needs_consent && d.id.len() <= 256)
        .flat_map(|d| {
            d.zones.iter().filter(|z| (1..=4096).contains(&z.count) && z.id.len() <= 256).map(|z| Zone {
                id: d.id.clone(),
                zone: z.id.clone(),
                label: format!("{} / {}", d.name, z.name),
                pixels: vec![Rgb::BLACK; z.count],
                last: None,
                dirty: false,
            })
        })
        .take(256)
        .collect()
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
        out.extend(1u16.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        string(&mut out, "Direct");
        // mode value, per-LED flag, speed, optional brightness range, colour
        // range, speed, optional brightness, direction and per-LED mode.
        for n in [0u32, 1 << 5, 0, 0] {
            out.extend(n.to_le_bytes());
        }
        if version >= 3 {
            out.extend([0; 8]);
        }
        out.extend([0; 12]);
        if version >= 3 {
            out.extend([0; 4]);
        }
        out.extend(0u32.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(0u16.to_le_bytes());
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
        out.extend(count.to_le_bytes());
        for i in 0..count {
            string(&mut out, &format!("LED {}", i + 1));
            out.extend(u32::from(i).to_le_bytes());
        }
        out.extend(count.to_le_bytes());
        for c in &self.pixels {
            out.extend([c.r, c.g, c.b, 0]);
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
        self.dirty = true;
        Some(())
    }

    fn flush(&mut self, cx: &Connection) -> io::Result<()> {
        if !self.dirty && self.last.is_none() {
            return Ok(());
        }
        let interval = if self.dirty { Duration::from_millis(32) } else { Duration::from_secs(1) };
        if self.last.is_some_and(|when| when.elapsed() < interval) {
            return Ok(());
        }
        if cx.stopped() || cx.snapshot().current().is_none() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let request = Request::StreamZone { device_id: self.id.clone(), zone: self.zone.clone(), pixels: self.pixels.clone() };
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
    let mut controllers = zones(cx.snapshot().current().ok_or(io::ErrorKind::NotConnected)?);
    let mut version = 0;
    let mut head = [0; 16];
    while !cx.stopped() {
        for zone in &mut controllers {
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
        let response = match op {
            40 => {
                version = word(&data).unwrap_or(4).min(4);
                4u32.to_le_bytes().to_vec()
            }
            0 => (controllers.len() as u32).to_le_bytes().to_vec(),
            1 => controllers.get(index as usize).map(|z| z.description(index, word(&data).unwrap_or(version).min(4))).unwrap_or_default(),
            150 | 200 => [8u32.to_le_bytes(), 0u32.to_le_bytes()].concat(),
            1050..=1052 => {
                controllers.get_mut(index as usize).and_then(|z| z.update(op, &data)).ok_or_else(invalid)?;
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
            id: "serial-secret".into(),
            zone: "ring".into(),
            label: "Ring".into(),
            pixels: vec![Rgb::BLACK; 2],
            last: None,
            dirty: false,
        }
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
