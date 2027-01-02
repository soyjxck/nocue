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
    streams: openrgb::Streams,
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

impl Connection {
    // The socket wakes every 200 ms to notice shutdown. All fragments of a
    // request share one deadline, including time spent waiting for its body.
    fn read_chunk(&self, stream: &mut impl io::Read, bytes: &mut [u8], since: Instant) -> io::Result<usize> {
        while !self.stopped() && since.elapsed() < REQUEST_TIMEOUT {
            match stream.read(bytes) {
                Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => continue,
                result if !self.stopped() && since.elapsed() < REQUEST_TIMEOUT => return result,
                _ => break,
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }

    fn fill(&self, stream: &mut impl io::Read, mut bytes: &mut [u8], since: Instant) -> io::Result<()> {
        while !bytes.is_empty() {
            let n = self.read_chunk(stream, bytes, since)?;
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
    pub fn update(&self, event: &ServiceEvent, age: Duration) {
        if !self.available {
            return;
        }
        let Ok(mut data) = self.data.lock() else { return };
        match event {
            ServiceEvent::State(s) => data.state = Instant::now().checked_sub(age).map(|seen| (seen, s.clone())),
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
        let (slot, port, limit, name) = match kind {
            Kind::Web => (&mut self.web, 6744, web::MAX_CLIENTS, "dashboard-client"),
            Kind::Rgb => (&mut self.rgb, 6743, openrgb::MAX_CLIENTS, "openrgb-client"),
        };
        if !on {
            *slot = None;
            return Ok(());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .map_err(|_| format!("Cannot open port {port}. Close any other app using that port and try again."))?;
        listener.set_nonblocking(true).map_err(|_| "Windows could not set up the local connection.")?;
        let stop = Arc::new(AtomicBool::new(false));
        let cx = Arc::new(Connection { data: self.data.clone(), service, stop: stop.clone(), streams: Default::default() });
        thread::Builder::new()
            .name(format!("localhost-{port}"))
            .spawn(move || {
                let mut clients: Vec<thread::JoinHandle<()>> = Vec::new();
                while !cx.stopped() {
                    match listener.accept() {
                        Ok((stream, addr)) if addr.ip().is_loopback() && !cx.stopped() => {
                            // A browser can open a connection before it has a request.
                            // Let other clients proceed, with a separate cap per listener.
                            clients.retain(|client| !client.is_finished());
                            if clients.len() >= limit {
                                drop(stream);
                                thread::sleep(Duration::from_millis(50));
                                continue;
                            }
                            let client = cx.clone();
                            if let Ok(worker) = thread::Builder::new().name(name.into()).spawn(move || {
                                let _ = client.serve(kind, stream);
                            }) {
                                clients.push(worker);
                            }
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
    use std::{
        collections::VecDeque,
        io::{Cursor, Read, Write},
    };

    #[derive(Default)]
    struct Wire {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
        stalls: VecDeque<(u64, io::ErrorKind)>,
        waiting_body: Option<Vec<u8>>,
        replace_after_reply: Option<(Arc<Mutex<Snapshot>>, Arc<SystemState>)>,
    }
    impl Read for Wire {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if let Some((_, kind)) = self.stalls.pop_front_if(|(at, _)| *at == self.input.position()) {
                return Err(kind.into());
            }
            let len = buf.len().min(5);
            self.input.read(&mut buf[..len])
        }
    }
    impl Write for Wire {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.output.extend(buf);
            if self.output.len() >= 20
                && let Some((live, replacement)) = self.replace_after_reply.take()
            {
                live.lock().unwrap().state = Some((Instant::now(), replacement));
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            if self.output == b"HTTP/1.1 100 Continue\r\n\r\n"
                && let Some(body) = self.waiting_body.take()
            {
                self.input.get_mut().extend(body);
            }
            Ok(())
        }
    }
    pub(super) fn fixture() -> (Connection, Arc<DemoService>) {
        let service = Arc::new(DemoService::on(Pc::Small, Case::Normal));
        let mut snapshot = service.state();
        for d in &mut Arc::make_mut(&mut snapshot).devices {
            d.connected = true;
            d.needs_consent = false;
        }
        let state = Snapshot { state: Some((Instant::now(), snapshot)), config: Some(service.config()) };
        (
            Connection { service: service.clone(), data: Arc::new(Mutex::new(state)), stop: Arc::default(), streams: Default::default() },
            service,
        )
    }
    #[test]
    fn powershell_waits_for_continue_and_short_socket_timeouts_do_not_lose_the_request() {
        use io::ErrorKind::{TimedOut, WouldBlock};
        let (cx, service) = fixture();
        let body = br#"{"brightness":65}"#;
        let head = format!(
            "POST /api/control HTTP/1.1\r\nHost: 127.0.0.1:6744\r\nOrigin: http://127.0.0.1:6744\r\n\
            Content-Length: {}\r\nContent-Type: application/json\r\nX-noCUE: control\r\nExpect: 100-continue\r\n\r\n",
            body.len()
        );
        let mut rejected = Wire { input: Cursor::new(head.replace("Origin: http", "Origin: https").into_bytes()), ..Default::default() };
        web::handle(&cx, &mut rejected).unwrap();
        assert!(rejected.output.starts_with(b"HTTP/1.1 403 Forbidden"));
        assert!(service.take_asked().is_empty());

        let end = head.len() as u64;
        let mut wire = Wire {
            input: Cursor::new(head.as_bytes().to_vec()),
            stalls: [(0, TimedOut), (0, WouldBlock), (5, WouldBlock), (end, TimedOut), (end + 5, WouldBlock)].into(),
            waiting_body: Some(body.to_vec()),
            ..Default::default()
        };
        web::handle(&cx, &mut wire).unwrap();
        assert!(wire.stalls.is_empty());
        assert!(wire.output.starts_with(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK"));
        assert_eq!(service.take_asked(), [Request::Adjust(Adjustment::Brightness(65))]);

        let mut eager = Cursor::new([head.as_bytes(), body.as_slice()].concat());
        web::handle(&cx, &mut eager).unwrap();
        assert!(eager.get_ref()[head.len() + body.len()..].starts_with(b"HTTP/1.1 200 OK"));
        assert_eq!(service.take_asked(), [Request::Adjust(Adjustment::Brightness(65))]);
    }

    #[test]
    fn openrgb_retries_header_and_body_reads_but_respects_deadlines_and_shutdown() {
        use io::ErrorKind::{ConnectionReset, TimedOut, WouldBlock};
        let (cx, _) = fixture();
        let mut wire = Wire {
            input: Cursor::new(b"ORGB\0\0\0\0\x28\0\0\0\x04\0\0\0\x04\0\0\0".to_vec()),
            stalls: [(5, TimedOut), (10, WouldBlock), (16, WouldBlock), (16, TimedOut)].into(),
            ..Default::default()
        };
        openrgb::handle(&cx, &mut wire).unwrap();
        assert!(wire.stalls.is_empty());
        assert_eq!(wire.output.get(16..), Some(5u32.to_le_bytes().as_slice()));
        let mut unread = Cursor::new([1]);
        assert_eq!(cx.fill(&mut unread, &mut [0], Instant::now() - REQUEST_TIMEOUT).unwrap_err().kind(), TimedOut);
        wire.stalls.push_back((20, ConnectionReset));
        assert_eq!(cx.fill(&mut wire, &mut [0], Instant::now()).unwrap_err().kind(), ConnectionReset);
        cx.stop.store(true, Ordering::Release);
        assert_eq!(cx.fill(&mut unread, &mut [0], Instant::now()).unwrap_err().kind(), TimedOut);
        assert_eq!(unread.position(), 0);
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
            "/api/profiles",
            "/api/settings",
            "/api/lcd",
            "/api/zones",
            "/studio",
            "/studio/studio.js",
            "/studio/style.css",
            "/studio/core.js",
            "/studio/clock.js",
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
    fn only_explicit_zone_and_display_changes_reach_the_service() {
        use nocue_core::config::{EffectKind, ScreenFace};
        use serde_json::json;
        let (cx, service) = fixture();
        let post = |path: &str, header: &str, body: serde_json::Value| {
            let body = body.to_string();
            let raw = format!(
                "POST /api/{path} HTTP/1.1\r\nHost: 127.0.0.1:6744\r\nOrigin: http://127.0.0.1:6744\r\nContent-Length: {}\r\nContent-Type: application/json\r\nX-noCUE: {header}\r\n\r\n{body}",
                body.len()
            );
            let mut wire = Wire { input: Cursor::new(raw.into_bytes()), ..Default::default() };
            web::handle(&cx, &mut wire).unwrap();
            String::from_utf8(wire.output).unwrap()
        };
        let snap = cx.snapshot();
        let live = snap.current().unwrap();
        let (id, device, zone) = nocue_engine::public::controls::live_zones(live).next().unwrap();
        let address = format!("{}/{}", device.id, zone.id);
        let identify = json!({"action":"identify","id":id});
        assert!(post("zone", "control", identify.clone()).contains("403 Forbidden"));
        for invalid in [
            json!({"action":"identify","id":address}),
            json!({"action":"identify","id":id,"extra":"yes"}),
            json!({"action":"set","id":id,"effect":"unknown"}),
            json!({"action":"set","id":id,"effect":{"static":null}}),
            json!({"action":"inherit","id":id,"effect":"off"}),
            json!({"action":"firmware","id":id}),
        ] {
            assert!(post("zone", "zone", invalid).contains("400 Bad Request"));
        }
        for invalid in [
            json!({"lcdRotation":45}),
            json!({"lcdBrightness":-1}),
            json!({"lcd":1}),
            json!({"lcdFace":"image"}),
            json!({"lcdFace":"slides"}),
            json!({"lcdFace":{"clock":null}}),
            json!({"speed":101}),
            json!({"color":"#aabbcc00"}),
            json!({"zoneEffect":{"zone":address,"effect":"off"}}),
            json!({"control":true}),
            json!({"fahrenheit":true,"lcd":false}),
        ] {
            assert!(post("control", "control", invalid).contains("400 Bad Request"));
        }
        assert!(service.take_asked().is_empty());
        for (doc, expected) in [
            (json!({"lcd":false}), Adjustment::Lcd(false)),
            (json!({"lcdBrightness":0}), Adjustment::LcdBrightness(0)),
            (json!({"lcdFace":"clock"}), Adjustment::LcdFace(ScreenFace::Clock)),
            (json!({"lcdRotation":90}), Adjustment::LcdRotation(90)),
            (json!({"lcdClock24":false}), Adjustment::LcdClock24(false)),
            (json!({"fahrenheit":true}), Adjustment::Fahrenheit(true)),
            (json!({"color":"#80ff00"}), Adjustment::Color(Rgb::new(128, 255, 0))),
        ] {
            assert!(post("control", "control", doc).contains("200 OK"));
            assert_eq!(service.take_asked(), [Request::Adjust(expected)]);
        }
        for (doc, expected) in [
            (identify.clone(), Request::Identify { zone: address.clone() }),
            (
                json!({"action":"set","id":id,"effect":"gradient"}),
                Request::Adjust(Adjustment::ZoneEffect { zone: address.clone(), effect: Some(EffectKind::Gradient) }),
            ),
            (json!({"action":"inherit","id":id}), Request::Adjust(Adjustment::ZoneEffect { zone: address, effect: None })),
        ] {
            assert!(post("zone", "zone", doc).contains("200 OK"));
            assert_eq!(service.take_asked(), [expected]);
        }
        let mut disconnected = live.clone();
        for device in &mut disconnected.devices {
            device.needs_consent = true;
        }
        cx.data.lock().unwrap().state = Some((Instant::now(), disconnected.into()));
        assert!(post("zone", "zone", identify.clone()).contains("400 Bad Request"));
        *cx.data.lock().unwrap() = Snapshot::default();
        assert!(post("zone", "zone", identify).contains("503 Service Unavailable"));
        assert!(service.take_asked().is_empty());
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
        assert_eq!(&wire.output[16..20], &5u32.to_le_bytes());
        assert!(!wire.output.windows(7).any(|s| s == b"Static\0"));
        assert!(wire.output.windows(7).any(|s| s == b"Direct\0"));
        let requests = service.take_asked();
        let [Request::StreamZone { device_id, zone, pixels }] = requests.as_slice() else { panic!("wrong requests") };
        let snapshot = cx.snapshot();
        let device = snapshot.current().unwrap().devices.iter().find(|d| d.id == *device_id).unwrap();
        assert!(device.zones.iter().any(|z| z.id == *zone && z.count == pixels.len()));
        assert_eq!(pixels[0], Rgb::new(12, 34, 56));
    }

    #[test]
    fn openrgb_v5_static_is_temporary_and_saved_releases_the_stream() {
        let (cx, service) = fixture();
        let mut input = Vec::new();
        let mut packet = |op: u32, body: &[u8]| {
            input.extend(b"ORGB");
            input.extend(0u32.to_le_bytes());
            input.extend(op.to_le_bytes());
            input.extend((body.len() as u32).to_le_bytes());
            input.extend(body);
        };
        packet(40, &5u32.to_le_bytes());
        packet(1, &5u32.to_le_bytes());
        let mut solid = vec![71, 0, 0, 0, 1, 0, 0, 0, 7, 0];
        solid.extend(b"Static\0");
        for n in [1u32, 80, 0, 0, 0, 100, 1, 1, 0, 50, 0, 2] {
            solid.extend(n.to_le_bytes());
        }
        solid.extend([1, 0, 120, 10, 200, 0]);
        packet(1101, &solid);
        packet(1102, &solid); // persistent mode saves are never forwarded
        let mut release = vec![66, 0, 0, 0, 2, 0, 0, 0, 6, 0];
        release.extend(b"Saved\0");
        release.extend(2u32.to_le_bytes());
        release.extend([0; 46]);
        packet(1101, &release);
        packet(1, &5u32.to_le_bytes());
        let mut wire = Wire { input: Cursor::new(input), ..Default::default() };
        openrgb::handle(&cx, &mut wire).unwrap();
        assert!(wire.output.windows(7).any(|x| x == b"Static\0"));
        assert!(wire.output.windows(6).any(|x| x == b"Saved\0"));
        assert!(wire.output.windows(15).any(|x| x == b"\x03\0\x02\0\0\0\x07\0Direct\0"));
        let requests = service.take_asked();
        let [Request::StreamZone { pixels, .. }] = requests.as_slice() else { panic!("unexpected request {requests:?}") };
        assert!(!pixels.is_empty() && pixels.iter().all(|c| *c == Rgb::new(60, 5, 100)));
    }

    #[test]
    fn openrgb_v5_drops_old_frames_until_the_replacement_is_rediscovered() {
        let (cx, service) = fixture();
        let mut replacement = cx.snapshot().current().unwrap().clone();
        for d in &mut replacement.devices {
            d.id = format!("replacement-{}", d.id);
        }
        let mut input = Vec::new();
        let mut packet = |op: u32, data: &[u8]| {
            input.extend(b"ORGB");
            input.extend(0u32.to_le_bytes());
            input.extend(op.to_le_bytes());
            input.extend((data.len() as u32).to_le_bytes());
            input.extend(data);
        };
        packet(40, &5u32.to_le_bytes());
        packet(1052, &[0, 0, 0, 0, 1, 2, 3, 0]);
        packet(0, &[]);
        packet(1052, &[0, 0, 0, 0, 4, 5, 6, 0]);
        packet(1, &5u32.to_le_bytes());
        packet(1052, &[0, 0, 0, 0, 7, 8, 9, 0]);
        let mut wire =
            Wire { input: Cursor::new(input), replace_after_reply: Some((cx.data.clone(), replacement.into())), ..Default::default() };
        openrgb::handle(&cx, &mut wire).unwrap();
        assert_eq!(&wire.output[20..36], b"ORGB\0\0\0\0\x64\0\0\0\0\0\0\0");
        let requests = service.take_asked();
        let [Request::StreamZone { device_id, pixels, .. }] = requests.as_slice() else { panic!("wrong frames") };
        assert!(device_id.starts_with("replacement-"));
        assert_eq!(pixels[0], Rgb::new(7, 8, 9));
    }

    #[test]
    fn only_live_service_data_is_exposed() {
        let mut connections = Integrations::default();
        assert!(!connections.on(Kind::Web) && !connections.on(Kind::Rgb));
        let event = ServiceEvent::State(Arc::default());
        connections.update(&event, Duration::ZERO);
        assert!(connections.data.lock().unwrap().current().is_none());
        connections.available = true;
        connections.update(&event, Duration::from_secs(5));
        assert!(connections.data.lock().unwrap().current().is_none(), "already stale on arrival");
        connections.update(&event, Duration::ZERO);
        assert!(connections.data.lock().unwrap().current().is_some());
        connections.update(&ServiceEvent::Disconnected, Duration::ZERO);
        assert!(connections.data.lock().unwrap().current().is_none());
    }
}
