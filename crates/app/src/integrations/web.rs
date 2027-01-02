// SPDX-License-Identifier: GPL-3.0-or-later
//! Tiny loopback-only dashboard. No filesystem routes or general IPC proxy.
use super::{Connection, REQUEST_TIMEOUT, Snapshot};
use nocue_core::{
    ipc::{Adjustment, Request},
    state::SystemState,
};
use nocue_engine::public::controls::{ZoneAction, profiles};
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    time::Instant,
};

pub(super) const MAX_CLIENTS: usize = 8;
const HOST: &str = "127.0.0.1:6744";
const ORIGIN: &str = "http://127.0.0.1:6744";
const JSON: &str = "application/json";
const MAX_HEAD: usize = 8192;

struct Query<'a> {
    path: &'a str,
    body: usize,
    expect_continue: bool,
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
    let mut expect_continue = false;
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
            "expect" if !expect_continue && value.eq_ignore_ascii_case("100-continue") => expect_continue = true,
            "x-nocue"
                if !action
                    && matches!(
                        (path, value),
                        ("/api/scene", "scene") | ("/api/control", "control") | ("/api/studio", "studio") | ("/api/zone", "zone")
                    ) =>
            {
                action = true
            }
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
        "GET" if body == 0 && !expect_continue => Some(Query { path, body, expect_continue }),
        "POST" if (1..=if path == "/api/studio" { super::studio::MAX_BYTES } else { 512 }).contains(&body) && origin && json && action => {
            Some(Query { path, body, expect_continue })
        }
        _ => None,
    }
}

fn public_state(s: &SystemState, snapshot: &Snapshot) -> Value {
    nocue_engine::public::public_state(s, snapshot.config.as_deref())
}

fn control(body: &[u8], snapshot: &Snapshot) -> Option<Request> {
    // Enum unit variants can also deserialize from objects. Only allow scalar JSON values here.
    let document: Value = serde_json::from_slice(body).ok()?;
    let value = document.as_object()?.values().next()?;
    if !(value.is_string() || value.is_boolean() || value.is_u64()) {
        return None;
    }
    let change: Adjustment = serde_json::from_slice(body).ok()?;
    // A raw service zone address must never come from HTTP. Resolve the opaque ID on /api/zone instead.
    match change {
        Adjustment::Profile(_)
        | Adjustment::Lights(_)
        | Adjustment::Brightness(_)
        | Adjustment::Effect(_)
        | Adjustment::Speed(_)
        | Adjustment::Reverse(_)
        | Adjustment::Color(_)
        | Adjustment::Fahrenheit(_)
        | Adjustment::Lcd(_)
        | Adjustment::LcdBrightness(_)
        | Adjustment::LcdRotation(_)
        | Adjustment::LcdFace(_)
        | Adjustment::LcdClock24(_) => change.valid(snapshot.config.as_ref()?).then_some(Request::Adjust(change)),
        Adjustment::ZoneEffect { .. } => None,
    }
}

fn zone(body: &[u8], snapshot: &Snapshot) -> Option<Request> {
    let document: Value = serde_json::from_slice(body).ok()?;
    if !document.as_object()?.values().all(Value::is_string) {
        return None;
    }
    let action: ZoneAction = serde_json::from_slice(body).ok()?;
    action.resolve(snapshot.current()?, snapshot.config.as_deref()?).map(|(request, _)| request)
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
        if used >= MAX_HEAD {
            return Ok(());
        }
        let n = cx.read_chunk(stream, &mut raw[used..], start)?;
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
    if received > request.body {
        return send(stream, "400 Bad Request", JSON, b"{}");
    }
    // Windows PowerShell waits for this before sending the JSON. Only
    // acknowledge a validated POST, and omit the interim reply for eager clients.
    if request.expect_continue && received == 0 {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        stream.flush()?;
    }
    // Only allocate a full frame after checking the host, origin, path and length.
    let mut frame;
    let rest = if request.body > rest.len() {
        frame = vec![0; request.body];
        frame[..received].copy_from_slice(&rest[..received]);
        frame.as_mut_slice()
    } else {
        rest
    };
    if received < request.body {
        cx.fill(stream, &mut rest[received..request.body], start)?;
    }
    if cx.stopped() || start.elapsed() >= REQUEST_TIMEOUT {
        return Ok(());
    }
    let snapshot = cx.snapshot();
    let ok = |s: &mut _, mime, data: &[u8]| send(s, "200 OK", mime, data);
    match request.path {
        "/" | "/index.html" => ok(stream, "text/html; charset=utf-8", include_bytes!("index.html")),
        "/dashboard.js" => ok(
            stream,
            "text/javascript; charset=utf-8",
            concat!(include_str!("../../../../integrations/displays/widgets.js"), "\n", include_str!("dashboard.js")).as_bytes(),
        ),
        "/studio" | "/studio/" => ok(stream, "text/html; charset=utf-8", include_bytes!("studio/index.html")),
        "/studio/core.js" => ok(stream, "text/javascript; charset=utf-8", include_bytes!("studio/core.js")),
        "/studio/clock.js" => ok(stream, "text/javascript; charset=utf-8", include_bytes!("studio/clock.js")),
        "/studio/studio.js" => ok(stream, "text/javascript; charset=utf-8", include_bytes!("studio/studio.js")),
        "/studio/style.css" => ok(stream, "text/css; charset=utf-8", include_bytes!("studio/style.css")),
        "/api/studio" => {
            let Some(state) = snapshot.current() else { return send(stream, "503 Service Unavailable", JSON, b"{}") };
            if request.body == 0 {
                let Some(config) = snapshot.config.as_deref() else { return send(stream, "503 Service Unavailable", JSON, b"{}") };
                let doc = super::studio::layout(state, config);
                return ok(stream, JSON, doc.to_string().as_bytes());
            }
            let Some(requests) = super::studio::decode(state, &rest[..request.body]) else {
                return send(stream, "400 Bad Request", JSON, b"{}");
            };
            for request in requests {
                if cx.stopped()
                    || start.elapsed() >= REQUEST_TIMEOUT
                    || cx.snapshot().current().is_none()
                    || cx.service.call(request, None).is_err()
                {
                    return send(stream, "409 Conflict", JSON, b"{}");
                }
            }
            ok(stream, JSON, br#"{"ok":true}"#)
        }
        "/style.css" => ok(stream, "text/css; charset=utf-8", include_bytes!("style.css")),
        "/manifest.webmanifest" => ok(stream, "application/manifest+json", include_bytes!("manifest.webmanifest")),
        "/icon.svg" => ok(stream, "image/svg+xml", include_bytes!("../../../../docs/images/nocue.svg")),
        "/icon.ico" | "/favicon.ico" => ok(stream, "image/x-icon", include_bytes!("../../assets/noCUE.ico")),
        "/metrics" => {
            let Some(state) = snapshot.current() else { return send(stream, "503 Service Unavailable", JSON, b"{}") };
            ok(stream, "text/plain; version=0.0.4; charset=utf-8", super::metrics::render(state).as_bytes())
        }
        "/api/scene" | "/api/control" | "/api/zone" if request.body > 0 => {
            if snapshot.current().is_none() {
                return send(stream, "503 Service Unavailable", JSON, b"{}");
            }
            let body = &rest[..request.body];
            let change = match request.path {
                "/api/scene" => scene(body, &snapshot),
                "/api/zone" => zone(body, &snapshot),
                _ => control(body, &snapshot),
            };
            let Some(change) = change else { return send(stream, "400 Bad Request", JSON, b"{}") };
            if cx.service.call(change, None).is_ok() {
                ok(stream, JSON, br#"{"ok":true}"#)
            } else {
                send(stream, "409 Conflict", JSON, b"{}")
            }
        }
        "/api/profiles" => {
            let (Some(_), Some(c)) = (snapshot.current(), snapshot.config.as_deref()) else {
                return send(stream, "503 Service Unavailable", JSON, b"{}");
            };
            ok(stream, JSON, profiles(c).to_string().as_bytes())
        }
        "/api/state" | "/api/controls" | "/api/sensors" | "/api/channels" | "/api/devices" | "/api/scenes" | "/api/alerts"
        | "/api/settings" | "/api/lcd" | "/api/zones" => {
            let Some(state) = snapshot.current() else { return send(stream, "503 Service Unavailable", JSON, b"{}") };
            if snapshot.config.is_none() && matches!(request.path, "/api/settings" | "/api/lcd" | "/api/zones") {
                return send(stream, "503 Service Unavailable", JSON, b"{}");
            }
            let resource = if request.path == "/api/state" {
                public_state(state, &snapshot)
            } else {
                let key = request.path.trim_start_matches("/api/");
                let Some(value) = nocue_engine::public::resource(key, state, snapshot.config.as_deref()) else {
                    return send(stream, "404 Not Found", JSON, b"{}");
                };
                value
            };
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
    use nocue_engine::public::sensor_key;
    #[test]
    fn browser_writes_require_explicit_matching_origin_and_bounded_json() {
        let text = format!(
            "POST /api/scene HTTP/1.1\r\nHost: {HOST}\r\nOrigin: {ORIGIN}\r\nContent-Length: 11\r\nContent-Type: application/json\r\nX-noCUE: scene"
        );
        assert_eq!(parse(&text).unwrap().body, 11);
        assert!(parse(&format!("{text}\r\nExpect: 100-Continue")).unwrap().expect_continue);
        for bad in [
            text.replace(HOST, "example.org"),
            text.replace(ORIGIN, "null"),
            text.replace("X-noCUE", "X-Other"),
            text.replace("11", "513"),
            format!("{text}\r\nContent-Length: 11"),
            format!("{text}\r\nTransfer-Encoding: chunked"),
            format!("{text}\r\nSec-Fetch-Site: cross-site"),
            format!("{text}\r\nExpect: other"),
            format!("{text}\r\nExpect: 100-continue, other"),
            format!("{text}\r\nExpect: 100-continue\r\nexpect: 100-continue"),
            format!("GET / HTTP/1.1\r\nHost: {HOST}\r\nExpect: 100-continue"),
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
