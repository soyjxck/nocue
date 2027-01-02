// SPDX-License-Identifier: GPL-3.0-or-later
//! Keys that report to noCUE, and whoever presses something for them. Nothing here learns what the user types: only extra keys report, and none
//! of them is ever written to the log.
use crate::{attempt, lighting::unplugged, lock, ms, options, platform, spawn, supervisor::Run, telemetry::Hub, time::Retry};
use nocue_core::{
    device::{DeviceResult, Family, Found},
    key::{Hands, KeyChange, KeyDevice, KeyJobs, KeyNews},
    limit::Limit,
    option::Options,
    state::DeviceState,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::Duration,
};

/// How long to wait for a key before looking whether everything is still as it was. A device waits for two seconds.
const TURN: Duration = ms(400);
const SETTINGS: &str = "key-settings";

/// Everybody who can press keys, and which keys are to report to them.
#[derive(Default)]
pub(crate) struct Desk(Mutex<Vec<(Arc<dyn Hands>, KeyJobs)>>);

impl Desk {
    pub fn lend(&self, hands: Arc<dyn Hands>, jobs: KeyJobs) {
        let mut all = lock(&self.0);
        // Another one in the same session is the same app, or an older one that is about to go.
        all.retain(|(old, _)| old.is_there() && old.session() != hands.session());
        all.push((hands, jobs));
    }

    /// The one that the user sees now, if there is any, with the keys of this device that are to report.
    fn of(&self, session: u32, device: &str) -> Option<(Arc<dyn Hands>, BTreeSet<String>)> {
        let all = lock(&self.0);
        let (hands, jobs) = all.iter().find(|(hands, _)| hands.session() == session && hands.is_there())?;
        Some((hands.clone(), jobs.get(device).cloned().unwrap_or_default()))
    }
}

/// Starts a thread for every device with such keys.
pub(crate) struct Keys {
    pub hub: Arc<Hub>,
    pub families: Vec<Arc<dyn Family<dyn KeyDevice>>>,
    /// By device. One that is stuck in its driver stays here until it comes back, and until then nobody else touches that device.
    pub threads: BTreeMap<String, JoinHandle<()>>,
    /// Which session the user sees.
    pub session: fn() -> u32,
}

impl Keys {
    pub fn work(&mut self, run: &Arc<Run>) {
        while !run.stop.is_requested() {
            for family in self.families.clone() {
                for found in family.find().unwrap_or_default() {
                    if self.threads.get(&found.id).is_some_and(|thread| !thread.is_finished()) {
                        continue;
                    }
                    self.hub.log.keep_out(&found.id);
                    let id = found.id.clone();
                    let mut listener =
                        Listener { hub: self.hub.clone(), family: family.clone(), found, session: self.session, down: BTreeMap::new() };
                    let run = run.clone();
                    let running = self.hub.devices_running.clone();
                    match spawn("keys", move || {
                        let _running = running;
                        listener.work(&run)
                    }) {
                        Ok(thread) => _ = self.threads.insert(id, thread),
                        Err(e) => self.hub.log.problem(&format!("Windows has no thread for some of the keys. {e}")),
                    }
                }
            }
            run.stop.wait(ms(2000));
        }
    }
}

struct Listener {
    hub: Arc<Hub>,
    family: Arc<dyn Family<dyn KeyDevice>>,
    found: Found,
    session: fn() -> u32,
    /// The keys that somebody was told are down, and who that was.
    down: BTreeMap<String, Arc<dyn Hands>>,
}

impl Listener {
    fn work(&mut self, run: &Run) {
        let mut retry = Retry::default();
        let mut was_there = false;
        while !run.stop.is_requested() {
            if !retry.ready(self.hub.clock.now()) {
                run.stop.wait(ms(200));
                continue;
            }
            let mut opened = None;
            let result = attempt(|| self.listen(&mut opened, &mut retry, run));
            let _ = attempt(|| self.let_go());
            lock(&self.hub.keys).remove(&self.found.id);
            self.hub.alert_of(&self.found.id, SETTINGS, None);
            was_there |= opened.is_some();
            if matches!(result, Some(Ok(false))) {
                if unplugged(&mut retry, self.hub.clock.now(), self.found.parent.is_some(), was_there) {
                    return;
                }
                continue;
            }
            if let Some(device) = opened {
                let _ = attempt(|| {
                    // Every key does again what it always did.
                    let _ = device.take_keys(&BTreeSet::new(), &Limit::time_only(ms(500)));
                    device.close();
                });
            }
            if !run.stop.is_requested() {
                if let Some(Err(e)) = result {
                    self.hub.log.problem(&format!("Keys of {} {:?} - {e}", self.found.name, e.fault));
                }
                retry.failed(self.hub.clock.now());
            }
        }
    }

    /// Nobody will hear when these come up any more, and whoever presses something for them would go on for ever.
    fn let_go(&mut self) {
        for (key, hands) in std::mem::take(&mut self.down) {
            hands.tell(&KeyNews { device_id: self.found.id.clone(), key, change: KeyChange::Up, usual: None });
        }
    }

    /// Until something fails or needs a new start. False if the device is not there.
    fn listen(&mut self, opened: &mut Option<Arc<dyn KeyDevice>>, retry: &mut Retry, run: &Run) -> DeviceResult<bool> {
        let id = self.found.id.clone();
        let hub = self.hub.clone();
        let options: Options = lock(&hub.settings).config.devices.get(&id).map(|d| d.options.clone()).unwrap_or_default();
        *opened = self.family.open(&id, &options, &Limit::new(ms(3000), &run.stop))?;
        let Some(device) = opened.clone() else { return Ok(false) };
        let mut options = options::Tracker::new(options);
        self.found.name.clone_from(&device.identity().name);
        let keys = device.keys().to_vec();
        let kind = device.kind().unwrap_or(nocue_core::state::DeviceKind::Accessory);
        let state = DeviceState {
            options: device.options(),
            keys: keys.clone(),
            parent: self.found.parent.clone(),
            ..hub.connected(kind, device.identity(), &[])
        };
        lock(&hub.keys).insert(id.clone(), state);
        let names: BTreeSet<_> = keys.iter().map(|key| key.id.clone()).collect();
        let mut taken: Option<BTreeSet<String>> = None;
        while !run.stop.is_requested() {
            let wanted = lock(&hub.settings).config.devices.get(&id).map(|d| d.options.clone()).unwrap_or_default();
            if let Some(change) = options.live(&*device, wanted, &hub, SETTINGS, &run.stop) {
                if change.reopens {
                    return Ok(true);
                }
                let shown = device.options();
                if let Some(state) = lock(&hub.keys).get_mut(&id) {
                    state.options = shown;
                }
            }
            let Some((hands, jobs)) = hub.desk.of((self.session)(), &id) else {
                // Nobody is there who could press anything, so nobody listens, and the device looks after its keys itself.
                self.let_go();
                if taken.take().is_some() {
                    device.take_keys(&BTreeSet::new(), &Limit::new(ms(1000), &run.stop))?;
                }
                run.stop.wait(ms(200));
                continue;
            };
            if self.down.values().any(|theirs| theirs.session() != hands.session()) {
                // Somebody else sits in front of the PC now.
                self.let_go();
            }
            let jobs: BTreeSet<_> = jobs.intersection(&names).cloned().collect();
            if taken.as_ref() != Some(&jobs) {
                device.take_keys(&jobs, &Limit::new(ms(1000), &run.stop))?;
                taken = Some(jobs);
            }
            let event = device.next_key(&Limit::new(TURN, &run.stop))?;
            retry.reset();
            let Some((event, key)) = event.and_then(|event| Some((event, keys.get(event.key)?))) else { continue };
            // The user may have changed while the driver waited for the key. A key from
            // that interval belongs to neither session with certainty.
            if run.stop.is_requested() || hands.session() != (self.session)() {
                self.let_go();
                continue;
            }
            // Even within one session the app can reconnect. Only the recipient of Down
            // can release that press, including when the device repeats Down.
            let recipient = match event.change {
                KeyChange::Down => self.down.entry(key.id.clone()).or_insert(hands).clone(),
                KeyChange::Up => {
                    let Some(owner) = self.down.remove(&key.id) else { continue };
                    owner
                }
                KeyChange::Clicked => hands,
            };
            recipient.tell(&KeyNews { device_id: id.clone(), key: key.id.clone(), change: event.change, usual: key.usual });
        }
        Ok(true)
    }
}

/// The session of whoever sits in front of the PC.
pub(crate) fn session() -> u32 {
    platform::active_session()
}
