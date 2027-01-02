// SPDX-License-Identifier: GPL-3.0-or-later
//! What nobody's cooling depends on: the sensors of the PC, power supplies and screens.
use crate::{
    SECOND, attempt,
    lighting::unplugged,
    lock, ms, options,
    platform::{self, Timer},
    spawn,
    supervisor::Run,
    telemetry::{Hub, Readings, Sample},
    time::{Retry, next, period},
};
use nocue_core::{
    config::{DeviceConfig, ScreenConfig},
    device::{DeviceError, DeviceResult, Family, Found, MeterDevice, ScreenDevice},
    limit::{Limit, Stop},
    option::{DeviceOption, Options},
    screen::{Framing, MediaLoader, ScreenInput, ScreenMedia, ScreenRenderer},
    sensor::{SensorSnapshot, SensorSource, Values},
    state::{Alert, AlertLevel, DeviceKind, DeviceState},
    store::{MediaLibrary, is_media_id},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::Duration,
};

#[cfg(test)]
mod tests;

const METER_SETTINGS: &str = "meter-settings";
const SCREEN_SETTINGS: &str = "screen-settings";

pub(crate) fn sensors(hub: &Hub, create: fn() -> Vec<Box<dyn SensorSource>>, run: &Run) {
    let mut retry = Retry::default();
    while !run.stop.is_requested() {
        if !retry.ready(hub.clock.now()) {
            run.stop.wait(ms(200));
            continue;
        }
        if let Some(mut sources) = attempt(create) {
            hub.log.event(&format!("Sensor sources connected ({}).", sources.len()));
            while !run.stop.is_requested() {
                let at = hub.clock.now();
                let mut sample = Sample { sensors: SensorSnapshot { at, ..Default::default() }, ..Default::default() };
                let mut failed = false;
                for source in &mut sources {
                    if run.stop.is_requested() {
                        break;
                    }
                    if let Some((values, info)) = attempt(|| {
                        let mut values = Values::new();
                        source.read_into(&mut values);
                        (values, source.sensors())
                    }) {
                        sample.sensors.values.extend(values);
                        sample.info.extend(info);
                    } else {
                        failed = true;
                    }
                }
                if run.stop.is_requested() {
                    break;
                }
                *lock(&hub.external) = Arc::new(sample);
                hub.gather();
                if failed {
                    break;
                }
                hub.alert("sensor", None);
                retry.reset();
                run.stop.wait(SECOND.saturating_sub(hub.clock.now().saturating_sub(at)));
            }
            if run.stop.is_requested() {
                run.cleanup.wait(ms(2000));
            }
        }
        if !run.stop.is_requested() {
            hub.alert("sensor", Some(Alert::new("sensor-failed", AlertLevel::Warning, "Some sensors are unavailable. Retrying.")));
            retry.failed(hub.clock.now());
        }
    }
    *lock(&hub.external) = Default::default();
}

fn options_of(hub: &Hub, id: &str) -> Options {
    lock(&hub.settings).config.devices.get(id).map(|DeviceConfig { options, .. }| options.clone()).unwrap_or_default()
}

/// Reads every power supply and the like once a second. One that does not answer costs the others up to a second.
pub(crate) fn meters(hub: &Hub, families: &[Arc<dyn Family<dyn MeterDevice>>], run: &Run) {
    let mut meters: BTreeMap<String, Meter> = BTreeMap::new();
    let mut due = Duration::ZERO;
    while !run.stop.is_requested() {
        let start = hub.clock.now();
        if start >= due {
            for family in families {
                for found in family.find().unwrap_or_default() {
                    hub.log.keep_out(&found.id);
                    meters.entry(found.id.clone()).or_insert_with(|| Meter::new(family.clone(), found));
                }
            }
            due = start.saturating_add(ms(5000));
        }
        for meter in meters.values_mut().take_while(|_| !run.stop.is_requested()) {
            meter.tick(hub, run);
        }
        // Whoever looks for devices begins again with one that is back.
        meters.retain(|_, meter| !meter.is_gone);
        if !meters.is_empty() {
            hub.gather();
        }
        run.stop.wait(SECOND.saturating_sub(hub.clock.now().saturating_sub(start)));
    }
    for meter in meters.values_mut() {
        meter.close(hub);
    }
    lock(&hub.meters).clear();
}

struct Meter {
    family: Arc<dyn Family<dyn MeterDevice>>,
    id: String,
    /// What it is and what it is called, as far as anybody knows.
    kind: DeviceKind,
    name: String,
    parent: Option<String>,
    device: Option<Arc<dyn MeterDevice>>,
    /// What the user has set for it, as it was when somebody last saw to it, and what the device had then.
    options: options::Tracker,
    shown: Vec<DeviceOption>,
    was_there: bool,
    retry: Retry,
    /// It was unplugged.
    is_gone: bool,
}

impl Meter {
    fn new(family: Arc<dyn Family<dyn MeterDevice>>, found: Found) -> Self {
        Self {
            family,
            id: found.id,
            kind: DeviceKind::PowerSupply,
            name: found.name,
            parent: found.parent,
            device: None,
            options: options::Tracker::default(),
            was_there: false,
            shown: vec![],
            retry: Retry::default(),
            is_gone: false,
        }
    }

    fn close(&mut self, hub: &Hub) {
        hub.alert_of(&self.id, METER_SETTINGS, None);
        if let Some(dev) = self.device.take() {
            let _ = attempt(|| dev.close());
        }
    }

    /// `None` if it is not there: whatever hangs on a receiver comes and goes, and everything else can be unplugged.
    fn read(&mut self, hub: &Hub, run: &Run) -> DeviceResult<Option<(DeviceState, Readings)>> {
        // A monitor must never receive saved preferences, even during open.
        let read_only = hub.read_only.load(std::sync::atomic::Ordering::SeqCst) || self.family.is_read_only();
        if read_only {
            self.options = options::Tracker::default();
            self.shown.clear();
        } else if let Some(dev) = self.device.clone() {
            let wanted = options_of(hub, &self.id);
            if self.options.due(&wanted, hub.clock.now()) {
                self.options.notice(hub, &self.id, METER_SETTINGS, &mut self.shown, dev.options());
            }
            if let Some(change) = self.options.live(&*dev, wanted, hub, METER_SETTINGS, &run.stop) {
                self.shown = dev.options();
                if change.reopens {
                    self.close(hub);
                }
            }
        } else {
            self.options = options::Tracker::new(options_of(hub, &self.id));
        }
        let opened = self.device.is_none();
        let dev = match self.device.clone() {
            Some(dev) => dev,
            None => {
                let Some(dev) = self.family.open(&self.id, self.options.opening(), &Limit::new(ms(2000), &run.stop))? else {
                    return Ok(None);
                };
                self.was_there = true;
                self.name.clone_from(&dev.identity().name);
                self.kind = dev.kind().unwrap_or(self.kind);
                if !read_only {
                    self.shown = dev.options();
                }
                self.device.insert(dev).clone()
            }
        };
        let at = hub.clock.now();
        let list = dev.read(&Limit::new(ms(1000), &run.stop))?;
        if opened {
            hub.log.event(&format!("{} connected.", self.name));
        }
        let list = list.into_iter().map(|m| (m.id, m.name, m.kind, Some(m.value))).collect();
        if !read_only {
            self.options.notice(hub, &self.id, METER_SETTINGS, &mut self.shown, dev.options());
        }
        let (options, parent) = (self.shown.clone(), self.parent.clone());
        let state = DeviceState { options, parent, ..hub.connected(self.kind, dev.identity(), &[]) };
        Ok(Some((state, Readings { at, list })))
    }

    fn tick(&mut self, hub: &Hub, run: &Run) {
        if !self.retry.ready(hub.clock.now()) {
            return;
        }
        match attempt(|| self.read(hub, run)).unwrap_or_else(|| Err(DeviceError::bad_reply("Reading it failed."))) {
            Ok(Some(news)) => {
                self.retry.reset();
                lock(&hub.meters).insert(self.id.clone(), news);
            }
            Ok(None) => {
                self.is_gone = unplugged(&mut self.retry, hub.clock.now(), self.parent.is_some(), self.was_there);
                lock(&hub.meters).remove(&self.id);
            }
            Err(_) if run.stop.is_requested() => {}
            Err(e) => {
                hub.log.problem(&format!("{} {:?} - {e}", self.name, e.fault));
                self.close(hub);
                self.retry.failed(hub.clock.now());
                let missing = DeviceState { parent: self.parent.clone(), ..hub.missing(self.kind, &self.id, &self.name) };
                lock(&hub.meters).insert(self.id.clone(), (missing, Readings::default()));
            }
        }
    }
}

/// How long before a picture is needed somebody begins to load it.
const AHEAD: Duration = ms(10_000);

/// The pictures that a screen needs now or in a moment. They are loaded beside the screen, which goes on meanwhile.
#[derive(Default)]
struct Pictures(Vec<Picture>);

/// `None` until there is something, and an error if that did not work.
type Loaded = Option<Result<Arc<dyn ScreenMedia>, ()>>;

struct Picture {
    id: String,
    framing: Framing,
    media: Arc<Mutex<Loaded>>,
    is_loading: bool,
    retry: Retry,
    stop: Stop,
}

impl Drop for Picture {
    /// Nobody needs it any more, so nobody goes on loading it.
    fn drop(&mut self) {
        self.stop.request();
    }
}

impl Pictures {
    fn update(&mut self, wanted: &[(String, Framing)], shelf: &Shelf, hub: &Hub, screen: &str) {
        self.0.retain(|picture| wanted.iter().any(|(id, framing)| picture.is(id, *framing)));
        for (id, framing) in wanted {
            if !self.0.iter().any(|picture| picture.is(id, *framing)) {
                self.0.push(Picture {
                    id: id.clone(),
                    framing: *framing,
                    media: Arc::default(),
                    is_loading: false,
                    retry: Retry::default(),
                    stop: Stop::new(),
                });
            }
        }
        let mut is_broken = false;
        for picture in &mut self.0 {
            picture.load(shelf, hub);
            is_broken |= matches!(*lock(&picture.media), Some(Err(())));
        }
        let alert = || Alert::new("media-error", AlertLevel::Warning, "Could not load the screen picture. Retrying.");
        hub.alert_of(screen, "media", is_broken.then(alert));
    }

    fn get(&self, id: &str, framing: Framing) -> Option<Arc<dyn ScreenMedia>> {
        let picture = self.0.iter().find(|picture| picture.is(id, framing))?;
        lock(&picture.media).as_ref()?.clone().ok()
    }

    fn is_loading(&self) -> bool {
        self.0.iter().any(|picture| picture.is_loading && lock(&picture.media).is_none())
    }
}

/// Where pictures come from.
#[derive(Clone)]
struct Shelf {
    files: Arc<dyn MediaLibrary>,
    loader: Arc<dyn MediaLoader>,
}

impl Picture {
    fn is(&self, id: &str, framing: Framing) -> bool {
        self.id == id && self.framing == framing
    }

    fn load(&mut self, shelf: &Shelf, hub: &Hub) {
        let has_failed = matches!(*lock(&self.media), Some(Err(())));
        if has_failed && self.is_loading {
            self.is_loading = false;
            self.retry.failed(hub.clock.now());
        }
        if self.is_loading || lock(&self.media).as_ref().is_some_and(|media| media.is_ok()) || !self.retry.ready(hub.clock.now()) {
            return;
        }
        let (id, framing, media, shelf, stop) = (self.id.clone(), self.framing, self.media.clone(), shelf.clone(), self.stop.clone());
        let load = move || {
            let loaded = attempt(|| {
                let file = is_media_id(&id).then(|| shelf.files.get(&id).ok())??;
                shelf.loader.load_framed(&file, framing, &stop).ok()
            });
            *lock(&media) = Some(loaded.flatten().ok_or(()));
        };
        if spawn("picture", load).is_ok() {
            // An error stays until there is something better, so that the user sees it.
            self.is_loading = true;
        } else {
            self.retry.failed(hub.clock.now());
        }
    }
}

/// Starts a thread for every screen.
pub(crate) struct Screens {
    pub hub: Arc<Hub>,
    pub families: Vec<Arc<dyn Family<dyn ScreenDevice>>>,
    pub files: Arc<dyn MediaLibrary>,
    pub loader: Arc<dyn MediaLoader>,
    pub renderer: fn() -> Box<dyn ScreenRenderer>,
    /// By device. One that is stuck in its driver stays here until it comes back, and until then nobody else touches that screen.
    pub threads: BTreeMap<String, JoinHandle<()>>,
}

impl Screens {
    pub fn work(&mut self, run: &Arc<Run>) {
        while !run.stop.is_requested() {
            for family in self.families.clone() {
                let found = family.find().unwrap_or_else(|e| {
                    self.hub.log.problem(&format!("Looking for screens of the kind {} {:?} - {e}", family.name(), e.fault));
                    vec![]
                });
                for found in found {
                    if self.threads.get(&found.id).is_some_and(|thread| !thread.is_finished()) {
                        continue;
                    }
                    self.hub.log.keep_out(&found.id);
                    let mut screen = Screen {
                        hub: self.hub.clone(),
                        family: family.clone(),
                        shelf: Shelf { files: self.files.clone(), loader: self.loader.clone() },
                        renderer: self.renderer,
                        id: found.id.clone(),
                        name: found.name,
                        wireless: found.parent.is_some(),
                    };
                    let run = run.clone();
                    let running = self.hub.devices_running.clone();
                    match spawn("screen", move || {
                        let _running = running;
                        screen.work(&run)
                    }) {
                        Ok(thread) => _ = self.threads.insert(found.id, thread),
                        Err(e) => self.hub.log.problem(&format!("Windows has no thread for a screen. {e}")),
                    }
                }
            }
            run.stop.wait(ms(2000));
        }
    }
}

struct Screen {
    hub: Arc<Hub>,
    family: Arc<dyn Family<dyn ScreenDevice>>,
    shelf: Shelf,
    renderer: fn() -> Box<dyn ScreenRenderer>,
    id: String,
    name: String,
    wireless: bool,
}

impl Screen {
    fn kind(&self) -> DeviceKind {
        if self.family.is_status_display() { DeviceKind::Accessory } else { DeviceKind::Screen }
    }

    fn config(&self) -> (ScreenConfig, bool) {
        let settings = lock(&self.hub.settings).config.clone();
        (settings.screen_of(&self.id).clone(), settings.general.fahrenheit)
    }

    fn work(&mut self, run: &Run) {
        let mut retry = Retry::default();
        let mut was_there = false;
        while !run.stop.is_requested() {
            if (!self.family.is_status_display() && !self.config().0.enabled) || !retry.ready(self.hub.clock.now()) {
                run.stop.wait(ms(200));
                continue;
            }
            let mut opened = None;
            let result = attempt(|| self.show(&mut opened, &mut retry, run));
            was_there |= opened.is_some();
            if matches!(result, Some(Ok(false))) {
                lock(&self.hub.screens).remove(&self.id);
                if unplugged(&mut retry, self.hub.clock.now(), self.wireless, was_there) {
                    self.hub.log.event(&format!("{} is no longer there.", self.name));
                    break;
                }
                continue;
            }
            if run.stop.is_requested() {
                run.cleanup.wait(ms(2000));
            }
            if let Some(dev) = opened {
                let _ = attempt(|| dev.release(&Limit::time_only(ms(500))));
                let _ = attempt(|| dev.close());
            }
            self.hub.alert_of(&self.id, "media", None);
            self.hub.alert_of(&self.id, SCREEN_SETTINGS, None);
            if !run.stop.is_requested() && !matches!(result, Some(Ok(_))) {
                if let Some(Err(e)) = result {
                    self.hub.log.problem(&format!("{} {:?} - {e}", self.name, e.fault));
                }
                retry.failed(self.hub.clock.now());
                let missing = self.hub.missing(self.kind(), &self.id, &self.name);
                lock(&self.hub.screens).insert(self.id.clone(), missing);
            } else {
                lock(&self.hub.screens).remove(&self.id);
            }
        }
        lock(&self.hub.screens).remove(&self.id);
    }

    /// Until the user switches it off or changes something that needs a new start, or something fails. False if it is not there.
    fn show(&mut self, opened: &mut Option<Arc<dyn ScreenDevice>>, retry: &mut Retry, run: &Run) -> DeviceResult<bool> {
        let hub = self.hub.clone();
        let options = options_of(&hub, &self.id);
        *opened = self.family.open(&self.id, &options, &Limit::new(ms(3000), &run.stop))?;
        let Some(dev) = opened.clone() else { return Ok(false) };
        let mut options = options::Tracker::new(options);
        self.name.clone_from(&dev.identity().name);
        let kind = self.kind();
        let report = || DeviceState { options: dev.options(), ..hub.connected(kind, dev.identity(), &[]) };
        lock(&hub.screens).insert(self.id.clone(), report());
        let mut announce = true;
        let mut connected = || {
            if std::mem::take(&mut announce) {
                hub.log.event(&format!("Screen connected: {}.", self.name));
            }
        };
        let mut renderer = (!self.family.is_status_display()).then(self.renderer);
        let minimum = period(dev.max_fps(), 60);
        let timer = Timer::new();
        let mut pictures = Pictures::default();
        // As the screen has it, and what the user wants, and since when.
        let mut brightness = None;
        let mut wish = (self.config().0.brightness, None);
        let mut due = hub.clock.now();
        let mut is_first = true;
        while !run.stop.is_requested() {
            let (config, fahrenheit) = self.config();
            if renderer.is_some() && !config.enabled {
                break;
            }
            let wanted = options_of(&hub, &self.id);
            if let Some(change) = options.live(&*dev, wanted, &hub, SCREEN_SETTINGS, &run.stop) {
                if change.reopens {
                    break;
                }
                lock(&hub.screens).insert(self.id.clone(), report());
            }
            let Some(renderer) = renderer.as_mut() else {
                dev.show_status(&hub.sensors().sensors, platform::wall_clock(), fahrenheit, &Limit::new(ms(900), &run.stop))?;
                connected();
                retry.reset();
                due = next(due, SECOND, hub.clock.now());
                timer.pause(due.saturating_sub(hub.clock.now()), &run.stop, run.event.as_ref());
                continue;
            };
            let now = hub.clock.now();
            let needed: Vec<_> = [now, now.saturating_add(AHEAD)]
                .into_iter()
                .filter_map(|time| config.picture(time))
                .map(|(id, framing)| (id.to_owned(), framing))
                .collect();
            pictures.update(&needed, &self.shelf, &hub, &self.id);
            if std::mem::take(&mut is_first) {
                // Better nothing new for a moment than a flash of the background.
                for _ in 0..150 {
                    if !pictures.is_loading() || run.stop.wait(ms(20)) {
                        break;
                    }
                }
            }
            let media = config.picture(now).and_then(|(id, framing)| pictures.get(id, framing));
            let sample = hub.sensors();
            let input = ScreenInput {
                config: &config,
                sensors: &sample.sensors,
                sensor_info: &sample.info,
                media: media.as_ref(),
                clock: platform::wall_clock(),
                time: now,
                fahrenheit,
            };
            let jpeg = renderer.render_jpeg(&input);
            let delay = renderer.next_change(&input).clamp(minimum, SECOND);
            if run.stop.is_requested() {
                break;
            }
            if wish.0 != config.brightness {
                wish = (config.brightness, Some(now));
            }
            // Perhaps a screen writes it down every time, and then it wears out while somebody plays with the slider.
            let is_settled = wish.1.is_none_or(|since| now.saturating_sub(since) >= SECOND);
            if is_settled && brightness != Some(config.brightness) {
                dev.set_brightness(config.brightness, &Limit::new(ms(500), &run.stop))?;
                brightness = Some(config.brightness);
            }
            if run.stop.is_requested() {
                break;
            }
            dev.show_jpeg(&jpeg, &Limit::new(ms(1000), &run.stop))?;
            connected();
            retry.reset();
            due = next(due, delay, hub.clock.now());
            timer.pause(due.saturating_sub(hub.clock.now()), &run.stop, run.event.as_ref());
        }
        Ok(true)
    }
}
