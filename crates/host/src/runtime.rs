// SPDX-License-Identifier: GPL-3.0-or-later
use std::{
    io::Write,
    path::Path,
    sync::{Arc, Mutex, OnceLock, atomic::Ordering::SeqCst, mpsc::sync_channel},
    thread,
    time::{Duration, Instant},
};

use crate::{
    Cooler, Factory, Parts, SECOND,
    api::Api,
    attempt,
    consent::Consent,
    cooling::Fleet,
    emergency::{Guard, LOOK},
    everyone::Everyone,
    keys::{self, Keys},
    lighting::Lights,
    lock,
    monitor::Clients,
    ms,
    options::Changed,
    peripheral::{self, Screens},
    platform, spawn,
    supervisor::{Job, Patience, Reason, Supervisor},
    telemetry::Hub,
    time::Clock,
};
use nocue_core::{
    config::NoCueConfig,
    ipc::Handler,
    state::{Alert, AlertLevel},
    store::{Log, SettingsStore},
};

#[cfg(target_os = "linux")]
pub(crate) const CONSOLE_WARNING: &str = "noCUE foreground service. Stop with Ctrl+C or SIGTERM.";
#[cfg(windows)]
pub(crate) const CONSOLE_WARNING: &str =
    "Ending this process by force leaves the fans frozen at their current speed. Stop noCUE with Ctrl+C to restore onboard cooling.";

/// Keeps what is said before there is a log. Somebody looks after the cooler before anything touches a disk.
#[derive(Default)]
pub(crate) struct LateLog {
    log: OnceLock<Arc<dyn Log>>,
    early: Mutex<Vec<(bool, String)>>,
}

impl LateLog {
    pub fn set(&self, log: Arc<dyn Log>) {
        // Whoever has something to say meanwhile waits, so that nothing gets lost or out of order.
        let mut early = lock(&self.early);
        for (is_problem, text) in early.drain(..) {
            if is_problem { log.problem(&text) } else { log.event(&text) }
        }
        let _ = self.log.set(log);
    }

    fn say(&self, is_problem: bool, text: &str) {
        let mut early = lock(&self.early);
        let Some(log) = self.log.get() else {
            early.push((is_problem, text.into()));
            return;
        };
        drop(early);
        if is_problem { log.problem(text) } else { log.event(text) }
    }
}

impl Log for LateLog {
    fn event(&self, text: &str) {
        self.say(false, text);
    }
    fn problem(&self, text: &str) {
        self.say(true, text);
    }
    fn keep_out(&self, secret: &str) {
        if let Some(log) = self.log.get() {
            log.keep_out(secret);
        }
    }
    fn recent(&self) -> String {
        self.log.get().map(|log| log.recent()).unwrap_or_default()
    }
    fn finish(&self, time: Duration) {
        if let Some(log) = self.log.get() {
            log.finish(time);
        }
    }
}

fn panic_log(log: Arc<dyn Log>) {
    // Never include the panic payload. It can contain a file name or device id.
    std::panic::set_hook(Box::new(move |info| {
        let site = info.location().map_or(0, |p| p.line());
        let thread = thread::current();
        log.problem(&format!("Unexpected panic on {} at line {site}.", thread.name().unwrap_or("worker")));
    }));
}

pub(crate) enum Worker {
    Waiting(Job),
    Running(thread::JoinHandle<()>),
}

impl Worker {
    fn launch(job: Job, hub: &Hub) -> Self {
        let mut worker = Self::Waiting(job);
        worker.try_start(hub);
        worker
    }

    fn try_start(&mut self, hub: &Hub) {
        let Self::Waiting(job) = self else { return };
        let name = job.name();
        match job.start() {
            Ok(thread) => {
                *self = Self::Running(thread);
                hub.alert(name, None);
            }
            Err(e) => {
                hub.log.problem(&format!("Could not start {name}. Retrying. {e}"));
                hub.alert(
                    name,
                    Some(Alert::new(
                        "worker-unavailable",
                        AlertLevel::Warning,
                        format!("noCUE could not start the {name} worker. It will try again."),
                    )),
                );
            }
        }
    }

    fn is_running(&self) -> bool {
        matches!(self, Self::Running(thread) if !thread.is_finished())
    }
}

// The store never waits on disk in current(). Keep a separate publisher anyway:
// neither a stuck first load nor a panicking update may block cooling.
pub(crate) fn settings(host: Arc<Supervisor>, store: Arc<dyn SettingsStore>) -> Worker {
    let (tx, rx) = sync_channel(1);
    let hub = host.hub.clone();
    let job = Job::new("settings publisher", move || {
        let mut ready = Some(tx);
        let mut loaded = attempt(|| store.wait_ready(ms(1500))).unwrap_or(true);
        while !host.done.is_requested() {
            keep_changes(&host, &*store);
            if attempt(|| host.refresh(&*store)).is_some() {
                if let Some(notify) = ready.take() {
                    let _ = notify.send(());
                }
            } else {
                lock(&host.hub.settings).usable = false;
            }
            // Every change shows itself. Only the end of the first load has nobody who does that.
            if loaded {
                host.done.wait(SECOND);
            } else {
                loaded = attempt(|| store.wait_ready(ms(250))).unwrap_or(true);
            }
        }
    });
    let worker = Worker::launch(job, &hub);
    if !worker.is_running() || rx.recv_timeout(ms(1500)).is_err() {
        hub.log.event("Settings unavailable after 1.5 seconds. Starting at full speed.");
    }
    worker
}

/// What the user has changed at a device itself is a setting like any other.
fn keep_changes(host: &Supervisor, store: &dyn SettingsStore) {
    let Some(current) = attempt(|| store.current()) else { return };
    if current.loading() {
        return;
    }
    let changed = std::mem::take(&mut *lock(&host.hub.changed));
    if changed.is_empty() {
        return;
    }
    let on = lock(&host.hub.scenes).clone();
    let prepare = host.hub.consent.before_save(current);
    let change = |config: &mut NoCueConfig| {
        prepare(config);
        for Changed { device_id, option, value } in &changed {
            // The value may have come from a scene.
            let on = if host.hub.is_passing(device_id, option) { &on[..] } else { &[] };
            config.keep_option(on, device_id, option, value.clone());
        }
    };
    if !matches!(attempt(|| store.update(&change)), Some(Ok(_))) {
        host.hub.log.problem("A setting that was changed at a device could not be saved.");
    }
}

#[cfg(windows)]
pub fn start(factory: Factory, folder: Option<&Path>, console: bool, ready: impl FnOnce() -> Result<(), String>) -> Result<i32, String> {
    start_beside(|clock| Arc::new(crate::monitor::Icue::new(clock)), factory, |_, _| Ok(()), folder, console, ready)
}

/// `clients`: who knows whether iCUE runs. `allow` may refuse what the factory has made, before any of it is used.
pub(crate) fn start_beside(
    clients: impl FnOnce(Clock) -> Arc<dyn Clients>,
    factory: Factory,
    allow: fn(&Parts, &Hub) -> Result<(), String>,
    folder: Option<&Path>,
    console: bool,
    ready: impl FnOnce() -> Result<(), String>,
) -> Result<i32, String> {
    let log = Arc::<LateLog>::default();
    panic_log(log.clone());
    let clock = Clock::new();
    let hub = Arc::new(Hub::new(clock.clone(), log.clone(), Consent::recall(factory.memory)));
    let host = Supervisor::new(hub, Guard::new(Arc::new(platform::terminate)), clients(clock), Patience::default());
    platform::introduce(host.clone())?;
    #[cfg(windows)]
    if !platform::stay_in_memory() {
        log.problem("Windows does not let noCUE keep its memory. It may react late when the PC runs out of it.");
    }
    let coolers = (factory.coolers)();
    let everyone = Everyone::recovering(coolers.clone());
    host.hub.consent.prepare(&everyone);
    // The last noCUE may have left a cooler frozen. From here on somebody sees to that, however long the rest takes.
    if let Err(e) = host.begin(Arc::new(everyone), LOOK) {
        host.finish();
        return Err(e);
    }
    let mut instance = None;
    let mut events = None;
    let outcome = attempt(|| {
        match platform::Events::register(console) {
            Ok(registered) => events = Some(registered),
            // Nobody could hand the cooler back when the window closes.
            Err(e) if console => return Err(e),
            // The cooler has no power while the PC sleeps, and after that the loop goes on.
            Err(e) => log.problem(&format!("Windows will not say when the PC goes to sleep. {e}")),
        }
        instance = take_lock(&host, factory, folder, console)?;
        let parts = (factory.parts)(folder)?;
        log.set(parts.log.clone());
        allow(&parts, &host.hub)?;
        drive(&host, coolers, parts, console, ready)
    });
    if !host.done.is_requested() {
        host.halt(Reason::Crash);
    }
    host.finish();
    drop(events);
    log.event("Stopped noCUE.");
    log.finish(ms(150));
    // Kept until the process has ended: a request from the app may still be saving something, and the next noCUE must not begin before.
    std::mem::forget(instance);
    outcome.ok_or("The host encountered an internal error.")?
}

/// Keeps others away from the data folder. The service waits a moment for whoever is just ending or cleaning up, and then goes ahead
/// without it: Windows runs it only once, and a file is no reason to leave the cooler alone.
fn take_lock(host: &Supervisor, factory: Factory, folder: Option<&Path>, console: bool) -> Result<Option<std::fs::File>, String> {
    let start = Instant::now();
    loop {
        let problem = match (factory.lock)(folder) {
            Ok(None) => "There is no data folder to keep a lock in.".into(),
            Ok(file) => return Ok(file),
            Err(e) if console => return Err(e),
            Err(_) if start.elapsed() < SECOND * 5 && !host.done.wait(ms(100)) => continue,
            Err(e) => e,
        };
        host.hub.log.problem(&format!("{problem} Going on all the same."));
        return Ok(None);
    }
}

pub(crate) fn drive(
    host: &Arc<Supervisor>,
    coolers: Vec<Arc<dyn Cooler>>,
    parts: Parts,
    console: bool,
    ready: impl FnOnce() -> Result<(), String>,
) -> Result<i32, String> {
    let hub = &host.hub;
    hub.log.event(if console { "Starting noCUE in console mode." } else { "Starting noCUE as a Windows service." });
    if console {
        let _ = writeln!(std::io::stdout(), "{CONSOLE_WARNING}");
        let console_host = host.clone();
        let _ = spawn("console", move || {
            let _ = attempt(|| {
                let mut previous = String::new();
                while !console_host.done.is_requested() {
                    let state = console_host.hub.capture();
                    let text =
                        format!("{:?} {}", state.cooling, state.alerts.iter().map(|a| a.message.as_str()).collect::<Vec<_>>().join(" "));
                    if text != previous {
                        let _ = writeln!(std::io::stdout(), "{text}");
                        previous = text;
                    }
                    console_host.done.wait(SECOND);
                }
            });
        });
    }

    let mut workers = vec![settings(host.clone(), parts.settings.clone())];
    if host.done.is_requested() {
        return Ok(i32::from(host.failed.load(SeqCst)));
    }
    host.start(Fleet {
        hub: hub.clone(),
        guard: host.guard.clone(),
        coolers,
        controller: parts.controller,
        profiles: parts.profiles,
        known: Default::default(),
    })?;
    let mut jobs = vec![];
    let mut lights = Lights { hub: hub.clone(), families: parts.lights, effects: parts.effects, threads: Default::default() };
    jobs.push(host.configured_job("lighting", move |run| lights.work(run)));
    let mut screens = Screens {
        hub: hub.clone(),
        families: parts.screens,
        files: parts.media.clone(),
        loader: parts.media_loader,
        renderer: parts.renderer,
        threads: Default::default(),
    };
    jobs.push(host.configured_job("screens", move |run| screens.work(run)));
    let sensors = hub.clone();
    jobs.push(host.job("sensors", move |run| peripheral::sensors(&sensors, parts.sensors, run)));
    let meters = hub.clone();
    jobs.push(host.configured_job("meters", move |run| peripheral::meters(&meters, &parts.meters, run)));
    let mut keys = Keys { hub: hub.clone(), families: parts.keys, threads: Default::default(), session: keys::session };
    jobs.push(host.configured_job("keys", move |run| keys.work(run)));
    let strangers = hub.clone();
    jobs.push(host.job("strangers", move |run| {
        while !run.stop.is_requested() {
            *lock(&strangers.strangers) = (parts.strangers)();
            run.stop.wait(ms(5000));
        }
    }));
    let api = Arc::new(Api {
        host: host.clone(),
        settings: parts.settings,
        media: parts.media,
        memory: parts.memory_driver_installed,
        firmware: parts.firmware,
    });
    #[cfg(windows)]
    let done = host.done.clone();
    // Report a conflicting IPC owner to the foreground launcher immediately.
    #[cfg(target_os = "linux")]
    let _server = (parts.serve)(api as Arc<dyn Handler>)?;
    #[cfg(windows)]
    let log = hub.log.clone();
    #[cfg(windows)]
    jobs.push(Job::new("pipe", move || {
        let _ = attempt(|| match (parts.serve)(api as Arc<dyn Handler>) {
            Ok(_server) => while !done.wait(SECOND) {},
            Err(e) => log.problem(&format!("Pipe server failed. {e}")),
        });
    }));
    workers.extend(jobs.into_iter().map(|job| Worker::launch(job, hub)));
    ready()?;
    while !host.done.wait(SECOND) {
        for worker in &mut workers {
            worker.try_start(hub);
        }
    }
    // No worker, including a stuck screen or pipe client, may delay Windows shutdown.
    let start = Instant::now();
    while start.elapsed() < ms(180) && (workers.iter().any(Worker::is_running) || Arc::strong_count(&hub.devices_running) > 1) {
        thread::sleep(ms(5));
    }
    Ok(i32::from(host.failed.load(SeqCst)))
}
