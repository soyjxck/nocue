// SPDX-License-Identifier: GPL-3.0-or-later
//! A long-lived MCP session keeps a short, bounded window of coolant, CPU and GPU
//! temperatures. Nothing is recorded before its first tool call or written to disk.
use nocue_core::{
    config::NoCueConfig,
    ipc::{Request, Response, ServiceClient, ServiceEvent},
    sensor::ids,
    state::{CoolingStatus, SystemState},
};
use nocue_ipc::Client;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

// Linux Instant excludes suspend. Anchor BOOTTIME once so expiry and gaps
// include sleep without following changes to the user's wall clock.
#[cfg(target_os = "linux")]
fn now() -> Instant {
    use rustix::time::{ClockId, clock_gettime};
    static BASE: std::sync::OnceLock<(Instant, Duration)> = std::sync::OnceLock::new();
    let time = clock_gettime(ClockId::Boottime);
    let boot = Duration::new(time.tv_sec as u64, time.tv_nsec as u32);
    let (start, initial) = BASE.get_or_init(|| (Instant::now(), boot));
    start.checked_add(boot.saturating_sub(*initial)).unwrap_or_else(Instant::now)
}

#[cfg(windows)]
fn now() -> Instant {
    Instant::now()
}

const WAIT: Duration = Duration::from_secs(4);
const AGE: Duration = Duration::from_secs(5);
const HISTORY: Duration = Duration::from_secs(300);
const METRICS: [&str; 3] = [ids::COOLANT, ids::CPU_TEMPERATURE, ids::GPU_TEMPERATURE];

#[derive(Default)]
struct Buffer {
    connection: u64,
    live: Option<(Instant, Arc<SystemState>)>,
    mismatch: bool,
    temperatures: VecDeque<(Instant, [Option<f64>; 3])>,
}

impl Buffer {
    fn accept(&mut self, event: ServiceEvent, now: Instant) {
        match event {
            ServiceEvent::State(s) => {
                self.mismatch = false;
                self.live = Some((now, s.clone()));
                if self.temperatures.back().is_some_and(|(t, _)| now.saturating_duration_since(*t) < Duration::from_millis(750)) {
                    return;
                }
                while self.temperatures.len() >= 300
                    || self.temperatures.front().is_some_and(|(t, _)| now.saturating_duration_since(*t) > HISTORY)
                {
                    self.temperatures.pop_front();
                }
                self.temperatures.push_back((now, METRICS.map(|key| s.values.get(key).copied().filter(|x| x.is_finite()))));
            }
            ServiceEvent::Connected | ServiceEvent::Disconnected | ServiceEvent::VersionMismatch => {
                *self = Self {
                    connection: self.connection.wrapping_add(1),
                    mismatch: matches!(event, ServiceEvent::VersionMismatch),
                    ..Default::default()
                };
            }
            ServiceEvent::Key(_) | ServiceEvent::Config(_) => (),
        }
    }

    fn current(&self, now: Instant) -> Option<&Arc<SystemState>> {
        self.live.as_ref().filter(|(t, _)| now.saturating_duration_since(*t) < AGE).map(|(_, s)| s)
    }

    fn same_connection(&self, connection: u64, now: Instant) -> Result<&Arc<SystemState>, String> {
        if self.connection != connection {
            return Err("The service reconnected. Read the current devices and try again.".into());
        }
        self.current(now).ok_or_else(|| BUSY.into())
    }

    fn summary(&self, now: Instant) -> Value {
        let mut result = json!({});
        for (i, key) in METRICS.iter().enumerate() {
            let mut points = self
                .temperatures
                .iter()
                .filter(|(t, _)| now.saturating_duration_since(*t) <= HISTORY)
                .filter_map(|(t, s)| s[i].map(|v| (*t, v)));
            let Some((first, v)) = points.next() else { continue };
            let (mut n, mut low, mut high, mut sum, mut last) = (1usize, v, v, v, first);
            for (t, x) in points {
                n += 1;
                low = low.min(x);
                high = high.max(x);
                sum += x;
                last = t;
            }
            result[*key] = json!({"samples":n,"spanSeconds":last.saturating_duration_since(first).as_secs(),"minC":low,"maxC":high,"meanC":sum/n as f64});
        }
        result
    }
}

pub struct Snapshot {
    /// The service can save preferences but does not control physical devices.
    pub read_only: bool,
    /// A fresh state after a reconnect can have exactly the same settings as the old one.
    pub connection: u64,
    pub state: Arc<SystemState>,
    pub config: NoCueConfig,
    pub history: Value,
}

pub trait Backend {
    fn snapshot(&mut self) -> Result<Snapshot, String>;
    fn apply(&mut self, request: Request, connection: u64) -> Result<(), String>;
    /// The pairing guide needs successive service events, never repeated reads of the cached state.
    fn subscribe(&mut self, _: Box<dyn Fn(ServiceEvent) + Send + Sync>) -> Result<(), String> {
        Err("Pairing watch requires a live service. Try --demo pairing for an example snapshot.".into())
    }
}

#[derive(Default)]
pub struct Live {
    client: Option<Client>,
    cache: Arc<(Mutex<Buffer>, Condvar)>,
}

impl Live {
    #[cfg(debug_assertions)]
    pub fn simulated() -> Result<Self, String> {
        let name = std::env::var("NOCUE_PIPE").unwrap_or_default();
        if !name.strip_prefix("noCUE.Fake.").is_some_and(|s| (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric())) {
            return Err("Specify an isolated noCUE.Fake.* pipe for the simulator.".into());
        }
        let mut live = Self::default();
        live.listen(Client::without_check(&name));
        Ok(live)
    }

    fn connect(&mut self) {
        if self.client.is_none() {
            self.listen(Client::new());
        }
    }

    fn listen(&mut self, client: Client) {
        let target = self.cache.clone();
        client.listen(Box::new(move |event| {
            if let Ok(mut b) = target.0.lock() {
                b.accept(event, now());
                target.1.notify_all();
            }
        }));
        self.client = Some(client);
    }
}

const BUSY: &str = "No recent readings. Check the noCUE service and try again.";
impl Backend for Live {
    fn subscribe(&mut self, listener: Box<dyn Fn(ServiceEvent) + Send + Sync>) -> Result<(), String> {
        self.connect();
        self.client.as_ref().ok_or(BUSY)?.listen(listener);
        Ok(())
    }

    fn snapshot(&mut self) -> Result<Snapshot, String> {
        self.connect();
        let (lock, ready) = &*self.cache;
        let (guard, _) = ready
            .wait_timeout_while(lock.lock().map_err(|_| BUSY)?, WAIT, |b| !b.mismatch && b.current(now()).is_none())
            .map_err(|_| BUSY)?;
        if guard.mismatch {
            return Err("The noCUE service and command line need matching versions.".into());
        }
        guard.current(now()).ok_or(BUSY)?;
        let connection = guard.connection;
        drop(guard);
        let client = self.client.as_ref().ok_or(BUSY)?;
        let (Response::Info(info), _) = client.call(Request::Info, None)? else {
            return Err(BUSY.into());
        };
        let (Response::Config(config), _) = client.call(Request::Config, None)? else {
            return Err(BUSY.into());
        };
        let b = lock.lock().map_err(|_| BUSY)?;
        let now = now();
        Ok(Snapshot {
            read_only: info.read_only,
            connection,
            state: b.same_connection(connection, now)?.clone(),
            config,
            history: b.summary(now),
        })
    }
    fn apply(&mut self, request: Request, connection: u64) -> Result<(), String> {
        self.cache.0.lock().map_err(|_| BUSY)?.same_connection(connection, now())?;
        match self.client.as_ref().ok_or(BUSY)?.call(request, None)? {
            (Response::Config(_) | Response::Done, _) => Ok(()),
            _ => Err("The service did not confirm this change.".into()),
        }
    }
}

/// Used for local integration tests and trying clients on PCs without the service.
pub struct Demo(pub NoCueConfig);

impl Default for Demo {
    fn default() -> Self {
        use nocue_core::config::FanGroup;
        let groups = vec![
            FanGroup {
                id: "radiator".into(),
                name: "Radiator".into(),
                radiator_of: Some("simulated".into()),
                fans: (1..=3).map(|n| format!("simulated/{n}")).collect(),
            },
            FanGroup {
                id: "case".into(),
                name: "Case".into(),
                radiator_of: None,
                fans: (4..=6).map(|n| format!("simulated/{n}")).collect(),
            },
        ];
        Self(NoCueConfig { groups, ..Default::default() })
    }
}

impl Backend for Demo {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        use nocue_core::{
            device::{ChannelKind, LedShape, LedZone},
            sensor::{SensorInfo, SensorKind},
            state::{ChannelState, DeviceKind, DeviceState},
        };
        let mut state = SystemState {
            cooling: CoolingStatus::Normal,
            active_profile_id: self.0.cooling.active_profile_id.clone(),
            ..Default::default()
        };
        state.devices.push(DeviceState {
            kind: DeviceKind::Cooler,
            id: "simulated".into(),
            parent: None,
            name: "Demo controller".into(),
            firmware: None,
            is_tested: false,
            connected: true,
            problem: None,
            needs_consent: false,
            cooling: Some(CoolingStatus::Normal),
            zones: vec![LedZone { id: "ring".into(), name: "Ring".into(), shape: LedShape::Ring, offset: 0, count: 12, places: vec![] }],
            options: vec![],
            keys: vec![],
        });
        state.sensors.push(SensorInfo::new(ids::COOLANT, "Demo coolant", SensorKind::Temperature));
        state.values.insert(ids::COOLANT.into(), 34.5);
        // The service also indexes each temperature by its controller.
        state.values.insert("simulated/coolant".into(), 34.5);
        state.devices.push(DeviceState {
            kind: DeviceKind::Accessory,
            id: "receiver:simulated".into(),
            parent: None,
            name: "Demo SLIPSTREAM receiver".into(),
            firmware: None,
            is_tested: false,
            connected: true,
            problem: None,
            needs_consent: false,
            cooling: None,
            zones: vec![],
            options: vec![],
            keys: vec![],
        });
        for (part, name, on) in [
            ("paired", "Devices paired", true),
            ("1.1B98", "1 · SABRE RGB PRO WIRELESS connected", true),
            ("2.1BAB", "2 · K100 AIR WIRELESS connected", false),
        ] {
            let id = format!("receiver:simulated/radio.{part}");
            state.sensors.push(SensorInfo::new(&id, name, SensorKind::Switch));
            state.values.insert(id, f64::from(on));
        }
        for i in 0..=6 {
            let pump = i == 0;
            let (rpm, duty) = match i {
                0 => (2350, 70),
                1..=3 => (1100, 45),
                _ => (850, 35),
            };
            state.channels.push(ChannelState {
                device_id: "simulated".into(),
                index: i,
                key: i.to_string(),
                kind: if pump { ChannelKind::Pump } else { ChannelKind::Fan },
                name: if pump { "Demo pump".into() } else { format!("Demo fan {i}") },
                rpm: Some(rpm),
                duty: Some(duty),
                target: None,
                follows: Some(ids::COOLANT.into()),
            });
        }
        if let Some(id) = &self.0.scene.id {
            state.scenes.push(id.clone());
        }
        let state = Arc::new(state);
        let now = now();
        let mut buffer = Buffer::default();
        buffer.accept(ServiceEvent::State(state.clone()), now);
        Ok(Snapshot { read_only: false, connection: 0, state, config: self.0.clone(), history: buffer.summary(now) })
    }
    fn apply(&mut self, request: Request, _: u64) -> Result<(), String> {
        match request {
            Request::Adjust(a) => a.apply(&mut self.0),
            Request::ChooseScene(id) => self.0.scene.id = id,
            Request::Identify { zone } if zone == "simulated/ring" => (),
            _ => return Err("Unavailable in demo".into()),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reconnect_rejects_an_in_flight_read_even_when_the_new_state_is_identical() {
        let mut b = Buffer::default();
        let t = now();
        let s = Demo::default().snapshot().unwrap().state;
        b.accept(ServiceEvent::Connected, t);
        b.accept(ServiceEvent::State(s.clone()), t);
        let old = b.connection;
        b.accept(ServiceEvent::State(s.clone()), t);
        assert!(b.same_connection(old, t).is_ok());
        b.accept(ServiceEvent::Disconnected, t);
        b.accept(ServiceEvent::Connected, t);
        b.accept(ServiceEvent::State(s), t);
        assert!(b.same_connection(old, t).is_err());
        assert!(b.same_connection(b.connection, t).is_ok());
        assert!(b.same_connection(b.connection, t + AGE).is_err());
    }

    #[test]
    fn samples_expire_and_are_discarded_on_reconnect() {
        let mut b = Buffer::default();
        let t = now();
        let s = Demo::default().snapshot().unwrap().state;
        for n in 0..450 {
            b.accept(ServiceEvent::State(s.clone()), t + Duration::from_secs(n));
        }
        let last = t + Duration::from_secs(449);
        let summary = b.summary(last);
        assert_eq!(summary[ids::COOLANT]["samples"], 300);
        assert_eq!(summary[ids::COOLANT]["meanC"], 34.5);
        assert!(summary.get("gpu.temperature").is_none());
        assert!(b.current(last + AGE).is_none());
        assert_eq!(b.summary(last + HISTORY + AGE), json!({}));
        b.accept(ServiceEvent::Disconnected, last);
        assert!(b.current(last).is_none());
        assert_eq!(b.summary(last), json!({}));
    }
}
