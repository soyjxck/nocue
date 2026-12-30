// SPDX-License-Identifier: GPL-3.0-or-later
//! Tiny loopback-only dashboard. No filesystem routes or general IPC proxy.
use super::{Connection, Snapshot};
use nocue_core::{
    config::EffectKind,
    cooling::ProfileCatalog,
    ipc::{Adjustment, Request},
    option::OptionValue,
    state::SystemState,
};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    time::{Duration, Instant},
};

const HOST: &str = "127.0.0.1:6744";
const ORIGIN: &str = "http://127.0.0.1:6744";
const JSON: &str = "application/json";
const MAX_HEAD: usize = 8192;

struct Query<'a> {
    path: &'a str,
    body: usize,
}

// Only the dashboard is allowed to send browser writes. A local script can
// supply the same explicit headers. Never accept HTTP framing ambiguities.
fn parse(head: &str) -> Option<Query<'_>> {
    let mut lines = head.split("\r\n");
    let mut request = lines.next()?.split(' ');
    let method = request.next()?;
    let path = request.next()?;
    if request.next()? != "HTTP/1.1" || request.next().is_some() || !path.starts_with('/') {
        return None;
    }
    let mut host = false;
    let mut origin = false;
    let mut length = None;
    let mut json = false;
    let mut action = false;
    for line in lines {
        let (key, val) = line.split_once(':')?;
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return None;
        }
        let value = val.trim();
        match key.to_ascii_lowercase().as_str() {
            "host" if !host && value == HOST => host = true,
            "origin" if !origin && value == ORIGIN => origin = true,
            "sec-fetch-site" if matches!(value, "same-origin" | "none") => (),
            "content-length" if length.is_none() && value.bytes().all(|c| c.is_ascii_digit()) => {
                length = Some(value.parse::<usize>().ok()?)
            }
            "content-type" if !json && value.eq_ignore_ascii_case(JSON) => json = true,
            "x-nocue" if !action && matches!((path, value), ("/api/scene", "scene") | ("/api/control", "control")) => action = true,
            "origin" | "host" | "content-length" | "content-type" | "transfer-encoding" | "expect" | "sec-fetch-site" | "x-nocue" => {
                return None;
            }
            _ => (),
        }
    }
    if !host {
        return None;
    }
    let body = length.unwrap_or_default();
    match method {
        "GET" if body == 0 => Some(Query { path, body }),
        "POST" if (1..=512).contains(&body) && origin && json && action => Some(Query { path, body }),
        _ => None,
    }
}

fn sensor_key(id: &str) -> String {
    if ["cpu.", "gpu.", "memory.", "cooler."].iter().any(|prefix| id.starts_with(prefix))
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.')
    {
        return id.to_owned();
    }
    // Device-qualified sensor IDs can contain a serial or port path.
    let key = id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |n, b| (n ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("sensor-{key:016x}")
}

fn public_state(s: &SystemState, snapshot: &Snapshot) -> Value {
    let preset = s.devices.iter().filter(|d| d.connected).flat_map(|d| &d.options).find_map(|o| match &o.value {
        OptionValue::Choice(v) if o.id == "edge.dashboard" && v != "none" => Some(v),
        _ => None,
    });
    let devices = s
        .devices
        .iter()
        .map(|d| {
            json!({"name":d.name,"kind":d.kind,"connected":d.connected,
        "firmware":d.firmware,"zones":d.zones.len()})
        })
        .collect::<Vec<_>>();
    let channels = s
        .channels
        .iter()
        .map(|c| {
            json!({"name":c.name,"kind":c.kind,"rpm":c.rpm,
        "duty":c.duty,"target":c.target})
        })
        .collect::<Vec<_>>();
    let sensors = s
        .sensors
        .iter()
        .map(|sensor| {
            json!({
                "key":sensor_key(&sensor.id),"name":sensor.name,"kind":sensor.kind,"value":s.values.get(&sensor.id)
            })
        })
        .collect::<Vec<_>>();
    let alerts = s.alerts.iter().map(|a| json!({"level":a.level,"message":a.message})).collect::<Vec<_>>();
    let scenes = snapshot
        .config
        .iter()
        .flat_map(|c| &c.scenes)
        .map(|scene| {
            json!({
                "id":scene.id,"name":scene.name,"active":s.scenes.contains(&scene.id)
            })
        })
        .collect::<Vec<_>>();
    let controls = snapshot.config.as_ref().map(|config| {
        let catalog = nocue_engine::Catalog::new();
        let profiles =
            catalog.built_in().iter().chain(&config.cooling.profiles).map(|p| json!({"id":p.id,"name":p.name})).collect::<Vec<_>>();
        let effects = EffectKind::ALL.iter().map(|k| json!({"id":k,"name":k.name()})).collect::<Vec<_>>();
        json!({"profile":config.cooling.active_profile_id,"profiles":profiles,"lights":config.lighting.enabled,
            "brightness":config.lighting.brightness,"effect":config.lighting.effect.kind,"effects":effects})
    });
    json!({"controls":controls,"cooling":s.cooling,"profile":s.active_profile_id,"preset":preset,"devices":devices,
        "channels":channels,"sensors":sensors,"alerts":alerts,"scenes":scenes})
}

fn control(body: &[u8], snapshot: &Snapshot) -> Option<Request> {
    let change: Adjustment = serde_json::from_slice(body).ok()?;
    change.valid(snapshot.config.as_ref()?).then_some(Request::Adjust(change))
}

fn scene(body: &[u8], snapshot: &Snapshot) -> Option<Request> {
    let value = serde_json::from_slice::<Value>(body).ok()?;
    if value.as_object()?.len() != 1 {
        return None;
    }
    let choice = value.get("id")?;
    if choice.is_null() {
        return Some(Request::ChooseScene(None));
    }
    let id = choice.as_str()?;
    snapshot.config.as_ref()?.scenes.iter().find(|s| s.id == id).map(|s| Request::ChooseScene(Some(s.id.clone())))
}

fn send(stream: &mut impl Write, status: &str, mime: &str, body: &[u8]) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\
        Connection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
        Referrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\n\
        Content-Security-Policy: default-src 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; form-action 'none'\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

pub(super) fn handle(cx: &Connection, stream: &mut (impl Read + Write)) -> io::Result<()> {
    let start = Instant::now();
    let mut raw = [0; MAX_HEAD + 512];
    let mut used = 0;
    let end = loop {
        if used >= MAX_HEAD || cx.stopped() || start.elapsed() > Duration::from_secs(2) {
            return Ok(());
        }
        let n = stream.read(&mut raw[used..])?;
        if n == 0 {
            return Ok(());
        }
        let from = used.saturating_sub(3);
        used += n;
        if let Some(i) = raw[from..used].windows(4).position(|w| w == b"\r\n\r\n") {
            break from + i;
        }
    };
    let (head, rest) = raw.split_at_mut(end + 4);
    let Some(request) = std::str::from_utf8(&head[..end]).ok().filter(|_| head.len() <= MAX_HEAD).and_then(parse) else {
        return send(stream, "403 Forbidden", JSON, b"{}");
    };
    let received = used - head.len();
    if received > request.body || rest.len() < request.body {
        return send(stream, "400 Bad Request", JSON, b"{}");
    }
    if received < request.body {
        cx.fill(stream, &mut rest[received..request.body], start)?;
    }
    if cx.stopped() || start.elapsed() > Duration::from_secs(2) {
        return Ok(());
    }
    let snapshot = cx.snapshot();
    let ok = |s: &mut _, mime, data: &[u8]| send(s, "200 OK", mime, data);
    match request.path {
        "/" | "/index.html" => ok(stream, "text/html; charset=utf-8", include_bytes!("index.html")),
        "/dashboard.js" => ok(stream, "text/javascript; charset=utf-8", include_bytes!("dashboard.js")),
        "/style.css" => ok(stream, "text/css; charset=utf-8", include_bytes!("style.css")),
        "/manifest.webmanifest" => ok(stream, "application/manifest+json", include_bytes!("manifest.webmanifest")),
        "/icon.svg" => ok(stream, "image/svg+xml", include_bytes!("../../../../docs/images/nocue.svg")),
        "/icon.ico" | "/favicon.ico" => ok(stream, "image/x-icon", include_bytes!("../../assets/noCUE.ico")),
        "/metrics" => {
            let Some(state) = snapshot.current() else { return send(stream, "503 Service Unavailable", JSON, b"{}") };
            ok(stream, "text/plain; version=0.0.4; charset=utf-8", super::metrics::render(state).as_bytes())
        }
        "/api/scene" | "/api/control" if request.body > 0 => {
            if snapshot.current().is_none() {
                return send(stream, "503 Service Unavailable", JSON, b"{}");
            }
            let body = &rest[..request.body];
            let change = if request.path == "/api/scene" { scene(body, &snapshot) } else { control(body, &snapshot) };
            let Some(change) = change else { return send(stream, "400 Bad Request", JSON, b"{}") };
            if cx.service.call(change, None).is_ok() {
                ok(stream, JSON, br#"{"ok":true}"#)
            } else {
                send(stream, "409 Conflict", JSON, b"{}")
            }
        }
        "/api/state" | "/api/controls" | "/api/sensors" | "/api/channels" | "/api/devices" | "/api/scenes" | "/api/alerts" => {
            let Some(state) = snapshot.current() else { return send(stream, "503 Service Unavailable", JSON, b"{}") };
            let doc = public_state(state, &snapshot);
            let resource = request.path.strip_prefix("/api/").and_then(|path| doc.get(path)).unwrap_or(&doc);
            ok(stream, JSON, resource.to_string().as_bytes())
        }
        _ => send(stream, "404 Not Found", JSON, b"{}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nocue_core::{
        config::NoCueConfig,
        scene::Scene,
        sensor::{SensorInfo, SensorKind},
    };
    #[test]
    fn browser_writes_require_explicit_matching_origin_and_bounded_json() {
        let text = format!(
            "POST /api/scene HTTP/1.1\r\nHost: {HOST}\r\nOrigin: {ORIGIN}\r\nContent-Length: 11\r\nContent-Type: application/json\r\nX-noCUE: scene"
        );
        assert_eq!(parse(&text).unwrap().body, 11);
        for bad in [
            text.replace(HOST, "example.org"),
            text.replace(ORIGIN, "null"),
            text.replace("X-noCUE", "X-Other"),
            text.replace("11", "513"),
            format!("{text}\r\nContent-Length: 11"),
            format!("{text}\r\nTransfer-Encoding: chunked"),
            format!("{text}\r\nSec-Fetch-Site: cross-site"),
        ] {
            assert!(parse(&bad).is_none());
        }
        assert!(parse("GET / HTTP/1.1\r\nHost: 127.0.0.1:6744").is_some());
        assert!(parse("GET / HTTP/1.1\r\nHost: localhost").is_none());
    }

    #[test]
    fn device_ids_and_serials_are_omitted_and_only_existing_scenes_can_be_chosen() {
        let config = NoCueConfig { scenes: vec![Scene { id: "gaming".into(), ..Default::default() }], ..Default::default() };
        let snapshot = Snapshot { config: Some(config.into()), ..Default::default() };
        let sensor = SensorInfo::new("hub:private/coolant", "Water", SensorKind::Temperature);
        let state = SystemState { sensors: vec![sensor], ..Default::default() };
        assert!(!public_state(&state, &snapshot).to_string().contains("private"));
        assert_eq!(sensor_key("gpu.load"), "gpu.load");
        assert_eq!(control(br#"{"profile":"max"}"#, &snapshot), Some(Request::Adjust(Adjustment::Profile("max".into()))));
        assert!(control(br#"{"profile":"unknown"}"#, &snapshot).is_none());
        assert!(control(br#"{"brightness":101}"#, &snapshot).is_none());
        assert!(control(br#"{"lights":true,"brightness":0}"#, &snapshot).is_none());
        assert!(control(br#"{"control":true}"#, &snapshot).is_none());
        assert_eq!(scene(br#"{"id":"gaming"}"#, &snapshot), Some(Request::ChooseScene(Some("gaming".into()))));
        assert_eq!(scene(br#"{"id":null}"#, &snapshot), Some(Request::ChooseScene(None)));
        assert!(scene(br#"{"id":"unknown"}"#, &snapshot).is_none());
        assert!(scene(br#"{"id":null,"key":1}"#, &snapshot).is_none());
    }
}
