// SPDX-License-Identifier: GPL-3.0-or-later
//! Explicitly enabled per app session. No listener in the demo, the service or at startup.
mod metrics;
mod openrgb;
mod studio;
mod web;

use nocue_core::{
    config::NoCueConfig,
    ipc::{ServiceClient, ServiceEvent},
    state::SystemState,
};
use std::{
    io,
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default, Clone)]
struct Snapshot {
    state: Option<(Instant, Arc<SystemState>)>,
    config: Option<Arc<NoCueConfig>>,
}

impl Snapshot {
    fn current(&self) -> Option<&SystemState> {
        self.state.as_ref().filter(|(seen, _)| seen.elapsed() < Duration::from_secs(5)).map(|(_, s)| s.as_ref())
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    Web,
    Rgb,
}

#[derive(Default)]
pub struct Integrations {
    pub available: bool,
    data: Arc<Mutex<Snapshot>>,
    web: Option<Listener>,
    rgb: Option<Listener>,
}

struct Listener(Arc<AtomicBool>);

impl Drop for Listener {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

struct Connection {
    data: Arc<Mutex<Snapshot>>,
    service: Arc<dyn ServiceClient>,
    stop: Arc<AtomicBool>,
}

impl Connection {
    fn fill(&self, stream: &mut impl io::Read, mut bytes: &mut [u8], since: Instant) -> io::Result<()> {
        while !bytes.is_empty() {
            if self.stopped() || since.elapsed() > Duration::from_secs(2) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let n = stream.read(bytes)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            bytes = &mut bytes[n..];
        }
        Ok(())
    }

    fn snapshot(&self) -> Snapshot {
        self.data.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn serve(&self, kind: Kind, mut stream: TcpStream) -> io::Result<()> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_millis(200)))?;
        stream.set_write_timeout(Some(Duration::from_millis(500)))?;
        stream.set_nodelay(true)?;
        match kind {
            Kind::Web => web::handle(self, &mut stream),
            Kind::Rgb => openrgb::handle(self, &mut stream),
        }
    }
}

impl Integrations {
    pub fn update(&self, event: &ServiceEvent) {
        if !self.available {
            return;
        }
        let Ok(mut data) = self.data.lock() else { return };
        match event {
            ServiceEvent::State(s) => data.state = Some((Instant::now(), s.clone())),
            ServiceEvent::Config(c) => data.config = Some(c.clone()),
            ServiceEvent::Key(_) => (),
            _ => *data = Snapshot::default(),
        }
    }

    pub fn on(&self, kind: Kind) -> bool {
        match kind {
            Kind::Web => self.web.is_some(),
            Kind::Rgb => self.rgb.is_some(),
        }
    }

    pub fn set(&mut self, kind: Kind, on: bool, service: Arc<dyn ServiceClient>) -> Result<(), String> {
        if !self.available || on == self.on(kind) {
            return Ok(());
        }
        let (slot, port) = match kind {
            Kind::Web => (&mut self.web, 6744),
            Kind::Rgb => (&mut self.rgb, 6743),
        };
        if !on {
            *slot = None;
            return Ok(());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .map_err(|_| format!("Cannot open port {port}. Close any other app using that port and try again."))?;
        listener.set_nonblocking(true).map_err(|_| "Windows could not set up the local connection.")?;
        let stop = Arc::new(AtomicBool::new(false));
        let cx = Connection { data: self.data.clone(), service, stop: stop.clone() };
        thread::Builder::new()
            .name(format!("localhost-{port}"))
            .spawn(move || {
                while !cx.stopped() {
                    match listener.accept() {
                        Ok((stream, addr)) if addr.ip().is_loopback() && !cx.stopped() => {
                            let _ = cx.serve(kind, stream);
                        }
                        _ => thread::sleep(Duration::from_millis(50)),
                    }
                }
            })
            .map_err(|_| "Windows could not start the local connection.")?;
        *slot = Some(Listener(stop));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::service::{Case, DemoService, Pc};
    use nocue_core::{
        color::Rgb,
        ipc::{Adjustment, Request},
    };
    use std::io::{Cursor, Read, Write};

    #[derive(Default)]
    struct Wire {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }
    impl Read for Wire {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let len = buf.len().min(5);
            self.input.read(&mut buf[..len])
        }
    }
    impl Write for Wire {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.output.extend(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    fn fixture() -> (Connection, Arc<DemoService>) {
        let service = Arc::new(DemoService::on(Pc::Small, Case::Normal));
        let mut snapshot = service.state();
        for d in &mut Arc::make_mut(&mut snapshot).devices {
            d.connected = true;
            d.needs_consent = false;
        }
        let state = Snapshot { state: Some((Instant::now(), snapshot)), config: Some(service.config()) };
        (Connection { service: service.clone(), data: Arc::new(Mutex::new(state)), stop: Arc::default() }, service)
    }
    #[test]
    fn dashboard_accepts_fragmented_requests_and_rejects_a_cross_origin_write() {
        let (cx, service) = fixture();
        let run = |input: String| {
            let mut wire = Wire { input: Cursor::new(input.into_bytes()), ..Default::default() };
            web::handle(&cx, &mut wire).unwrap();
            String::from_utf8(wire.output).unwrap()
        };
        for path in [
            "/",
            "/dashboard.js",
            "/manifest.webmanifest",
            "/style.css",
            "/api/state",
            "/api/devices",
            "/api/alerts",
            "/api/channels",
            "/api/controls",
            "/studio",
            "/studio/studio.js",
            "/studio/style.css",
            "/studio/core.js",
            "/api/studio",
            "/metrics",
        ] {
            let response = run(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:6744\r\n\r\n"));
            assert!(response.starts_with("HTTP/1.1 200 OK"), "{path}");
            assert!(response.contains("Cache-Control: no-store"));
            if path == "/api/state" {
                let doc: serde_json::Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
                assert!(doc["controls"]["effects"].as_array().unwrap().len() >= 29);
            }
        }
        let body = r#"{"brightness":44}"#;
        let post = format!(
            "POST /api/control HTTP/1.1\r\nHost: 127.0.0.1:6744\r\nOrigin: http://127.0.0.1:6744\r\nContent-Length: {}\r\nContent-Type: application/json\r\nX-noCUE: control\r\n\r\n{body}",
            body.len()
        );
        assert!(run(post.replace("http://127.0.0.1:6744", "https://example.org")).contains("403 Forbidden"));
        assert!(service.take_asked().is_empty());
        assert!(run(post).starts_with("HTTP/1.1 200 OK"));
        assert_eq!(service.take_asked(), [Request::Adjust(Adjustment::Brightness(44))]);
        *cx.data.lock().unwrap() = Snapshot::default();
        assert!(run("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:6744\r\n\r\n".into()).contains("503 Service Unavailable"));
    }
    #[test]
    fn studio_validates_entire_batches_and_only_targets_known_zones() {
        use serde_json::json;
        let (cx, service) = fixture();
        let snap = cx.snapshot();
        let live = snap.current().unwrap();
        let layout = studio::layout(live, snap.config.as_deref().unwrap());
        let zone = &layout["zones"][0];
        let id = zone["id"].as_str().unwrap();
        let n = zone["leds"].as_u64().unwrap() as usize;
        let row = json!({"id":id,"rgb":"0c2238".repeat(n)});
        let run = |body: serde_json::Value| {
            let body = body.to_string();
            let raw = format!(
                "POST /api/studio HTTP/1.1\r\nHost: 127.0.0.1:6744\r\nOrigin: http://127.0.0.1:6744\r\nContent-Length: {}\r\nContent-Type: application/json\r\nX-noCUE: studio\r\n\r\n{body}",
                body.len()
            );
            let mut wire = Wire { input: Cursor::new(raw.into_bytes()), ..Default::default() };
            web::handle(&cx, &mut wire).unwrap();
            String::from_utf8(wire.output).unwrap()
        };
        for invalid in [
            json!([]),
            json!([row, row]),
            json!([row,{"id":"foreign","rgb":"aabbcc"}]),
            json!([{"id":id,"rgb":"0c223"}]),
            json!([{"id":id,"rgb":"+12345".repeat(n)}]),
        ] {
            assert!(run(json!({"zones":invalid})).contains("400 Bad Request"));
            assert!(service.take_asked().is_empty());
        }
        assert!(run(json!({"zones":[row]})).contains("200 OK"));
        let requests = service.take_asked();
        let [Request::StreamZone { pixels, .. }] = requests.as_slice() else { panic!() };
        assert_eq!(pixels, &vec![Rgb::new(12, 34, 56); n]);
        let mut disconnected = live.clone();
        for d in &mut disconnected.devices {
            d.connected = false;
        }
        assert!(studio::decode(&disconnected, json!({"zones":[row]}).to_string().as_bytes()).is_none());
    }
    #[test]
    fn openrgb_negotiation_and_led_update_reach_only_the_selected_zone() {
        let (cx, service) = fixture();
        let mut input = Vec::new();
        let mut packet = |op: u32, body: &[u8]| {
            input.extend(b"ORGB");
            input.extend(0u32.to_le_bytes());
            input.extend(op.to_le_bytes());
            input.extend((body.len() as u32).to_le_bytes());
            input.extend(body);
        };
        packet(40, &4u32.to_le_bytes());
        packet(0, &[]);
        packet(1, &4u32.to_le_bytes());
        packet(1052, &[0, 0, 0, 0, 12, 34, 56, 0]);
        let mut wire = Wire { input: Cursor::new(input), ..Default::default() };
        openrgb::handle(&cx, &mut wire).unwrap();
        assert_eq!(&wire.output[..4], b"ORGB");
        assert_eq!(&wire.output[16..20], &4u32.to_le_bytes());
        assert!(wire.output.windows(7).any(|s| s == b"Direct\0"));
        let requests = service.take_asked();
        let [Request::StreamZone { device_id, zone, pixels }] = requests.as_slice() else { panic!("wrong requests") };
        let snapshot = cx.snapshot();
        let device = snapshot.current().unwrap().devices.iter().find(|d| d.id == *device_id).unwrap();
        assert!(device.zones.iter().any(|z| z.id == *zone && z.count == pixels.len()));
        assert_eq!(pixels[0], Rgb::new(12, 34, 56));
    }

    #[test]
    fn only_live_service_data_is_exposed() {
        let mut connections = Integrations::default();
        assert!(!connections.on(Kind::Web) && !connections.on(Kind::Rgb));
        let event = ServiceEvent::State(Arc::default());
        connections.update(&event);
        assert!(connections.data.lock().unwrap().current().is_none());
        connections.available = true;
        connections.update(&event);
        assert!(connections.data.lock().unwrap().current().is_some());
        connections.update(&ServiceEvent::Disconnected);
        assert!(connections.data.lock().unwrap().current().is_none());
    }
}
