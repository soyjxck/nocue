// SPDX-License-Identifier: GPL-3.0-or-later
//! Lights: a thread for each device, so that a slow one does not hold up the others. They draw for the same moment, so effects still run
//! across all of them.
use crate::{
    SECOND, attempt, lock, ms, options,
    platform::Timer,
    spawn,
    supervisor::Run,
    telemetry::{Hub, SharedLight},
    time::{Retry, next, period},
};
use nocue_core::{
    color::Rgb,
    config::LightingConfig,
    device::{DeviceError, DeviceResult, Family, Found, LightingDevice},
    lighting::LightingEngine,
    limit::Limit,
    sensor::SensorSnapshot,
    state::{DeviceKind, DeviceState},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::Ordering::SeqCst},
    thread::JoinHandle,
    time::Duration,
};

#[cfg(test)]
mod tests;

/// A receiver may keep listing a sleeping child. An enumeration hint (such as a memory driver)
/// can also outlive the hardware indefinitely. Only a previously connected wired device was unplugged.
pub(crate) fn unplugged(retry: &mut Retry, now: Duration, wireless: bool, was_there: bool) -> bool {
    if wireless {
        retry.later(now, ms(3000));
    } else if was_there {
        return true;
    } else {
        retry.failed(now);
    }
    false
}

const SETTINGS: &str = "light-settings";

/// Where the lights of one device come from.
#[derive(Clone)]
enum Source {
    /// They belong to a cooler, and the loop that controls it hands them out.
    Cooler,
    Family(Arc<dyn Family<dyn LightingDevice>>),
}

pub(crate) struct Lamp {
    id: String,
    /// What it is and what it is called, as far as anybody knows.
    kind: DeviceKind,
    name: String,
    parent: Option<String>,
    source: Source,
    device: Option<Arc<dyn LightingDevice>>,
    generation: Option<Arc<SharedLight>>,
    report: Option<DeviceState>,
    /// What the user has set for it, as it was when somebody last saw to it.
    options: options::Tracker,
    /// When to look whether the user has changed something at the device itself.
    look: Duration,
    retry: Retry,
    due: Duration,
    repeat: Duration,
    frame: Vec<Rgb>,
    last: Vec<Rgb>,
    /// Nobody has said yet that it is connected.
    is_new: bool,
    was_there: bool,
    /// It was unplugged. Whoever looks for devices starts again with it when it is back.
    is_gone: bool,
}

impl Lamp {
    pub fn of_cooler(id: String) -> Self {
        Self::new(Found { id, name: "Cooler".into(), parent: None, is_tested: true }, DeviceKind::Cooler, Source::Cooler)
    }

    pub fn of(family: Arc<dyn Family<dyn LightingDevice>>, found: Found) -> Self {
        Self::new(found, DeviceKind::Lights, Source::Family(family))
    }

    fn new(found: Found, kind: DeviceKind, source: Source) -> Self {
        Self {
            id: found.id,
            kind,
            name: found.name,
            parent: found.parent,
            source,
            device: None,
            generation: None,
            report: None,
            options: options::Tracker::default(),
            look: Duration::ZERO,
            retry: Retry::default(),
            due: Duration::ZERO,
            repeat: Duration::ZERO,
            frame: vec![],
            last: vec![],
            is_new: true,
            was_there: false,
            is_gone: false,
        }
    }

    fn close(&mut self, failed: bool, hub: &Hub) {
        // Only the cooling thread may close a shared handle.
        if matches!(self.source, Source::Family(_)) {
            hub.alert_of(&self.id, SETTINGS, None);
            if let Some(dev) = self.device.take() {
                let _ = attempt(|| {
                    let _ = dev.release(&Limit::time_only(ms(500)));
                    dev.close();
                });
            }
        } else if !failed {
            self.device = None;
            self.generation = None;
        }
        self.due = Duration::ZERO;
        self.repeat = Duration::ZERO;
        self.last.clear();
        self.report = None;
        if failed {
            self.retry.failed(hub.clock.now());
            self.report = matches!(self.source, Source::Family(_))
                .then(|| DeviceState { parent: self.parent.clone(), ..hub.missing(self.kind, &self.id, &self.name) });
        }
    }

    fn follow(&mut self, hub: &Hub) {
        if matches!(self.source, Source::Family(_)) {
            return;
        }
        let latest = lock(&hub.lights).get(&self.id).cloned();
        if match (&latest, &self.generation) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        } {
            return;
        }
        self.close(false, hub);
        self.device = latest.as_ref().map(|g| g.device.clone());
        self.generation = latest;
        self.retry.reset();
    }

    /// Opens it if necessary, and tells it what the user has changed since. The settings of a cooler are the business of its loop. False if it is
    /// not there: whatever hangs on a receiver comes and goes, and everything else can be unplugged.
    fn open(&mut self, ctx: &Frame<'_>) -> DeviceResult<bool> {
        let Source::Family(family) = self.source.clone() else { return Ok(self.device.is_some()) };
        let wanted = lock(&ctx.hub.settings).config.devices.get(&self.id).map(|d| d.options.clone()).unwrap_or_default();
        if let Some(dev) = self.device.clone() {
            if (ctx.now >= self.look || self.options.due(&wanted, ctx.now))
                && let Some(report) = &mut self.report
            {
                self.look = ctx.now.saturating_add(SECOND);
                self.options.notice(ctx.hub, &self.id, SETTINGS, &mut report.options, dev.options());
            }
            if let Some(change) = self.options.live(&*dev, wanted, ctx.hub, SETTINGS, &ctx.run.stop) {
                if change.reopens {
                    self.close(false, ctx.hub);
                } else if let Some(report) = &mut self.report {
                    report.options = dev.options();
                }
            }
        } else {
            self.options = options::Tracker::new(wanted);
        }
        if self.device.is_none() {
            self.device = family.open(&self.id, self.options.opening(), &Limit::new(ms(3000), &ctx.run.stop))?;
            self.is_new = true;
        }
        Ok(self.device.is_some())
    }

    fn draw(&mut self, ctx: &Frame<'_>) -> DeviceResult<()> {
        let Frame { hub, run, effects, config, sensors, now } = *ctx;
        self.follow(hub);
        if !self.retry.ready(now) || now < self.due || self.generation.as_ref().is_some_and(|g| g.lost.load(SeqCst)) {
            return Ok(());
        }
        let is_there = self.open(ctx)?;
        let Some(dev) = self.device.clone().filter(|_| is_there) else {
            self.report = None;
            self.is_gone =
                matches!(self.source, Source::Family(_)) && unplugged(&mut self.retry, now, self.parent.is_some(), self.was_there);
            return Ok(());
        };
        if !self.report.as_ref().is_some_and(|r| r.connected) {
            self.name.clone_from(&dev.identity().name);
            self.kind = dev.kind().unwrap_or(self.kind);
            let options = if matches!(self.source, Source::Cooler) { vec![] } else { dev.options() };
            let parent = self.parent.clone();
            self.report = Some(DeviceState { options, parent, ..hub.connected(self.kind, dev.identity(), dev.zones()) });
            self.was_there = true;
            self.due = now;
            self.look = now.saturating_add(SECOND);
        }
        let count = dev.led_count();
        if count > 65536 {
            return Err(DeviceError::bad_reply("Invalid LED count."));
        }
        self.frame.resize(count, Rgb::BLACK);
        let id = &dev.identity().id;
        let zones = dev.zones();
        let still = effects.is_still(config, id, zones);
        effects.render(config, id, zones, sensors, now, &mut self.frame);
        lock(&hub.stream).apply(id, zones, config, now, &mut self.frame);
        if let Some((zone, start)) = lock(&hub.flash).clone() {
            let elapsed = now.saturating_sub(start);
            if elapsed < ms(3000) {
                for z in zones {
                    if zone == format!("{id}/{}", z.id)
                        && let Some(pixels) = self.frame.get_mut(z.offset..z.offset.saturating_add(z.count))
                    {
                        pixels.fill(if elapsed.as_millis() % 500 < 250 { Rgb::WHITE } else { Rgb::BLACK });
                    }
                }
            }
        }
        let unchanged = still && !self.repeat.is_zero() && self.last == self.frame;
        if unchanged && now < self.repeat {
            self.due = next(self.due, ms(80), hub.clock.now()).min(self.repeat);
            return Ok(());
        }
        if run.stop.is_requested()
            || self.generation.as_ref().is_some_and(|g| !lock(&hub.lights).get(&self.id).is_some_and(|current| Arc::ptr_eq(current, g)))
        {
            return Ok(());
        }
        if let Err(e) = dev.show(&self.frame, &Limit::new(ms(500), &run.stop)) {
            if e.is_lost()
                && let Some(g) = &self.generation
            {
                g.lost.store(true, SeqCst);
            }
            return Err(e);
        }
        if std::mem::take(&mut self.is_new) {
            hub.log.event(&format!("Lights connected: {}.", self.name));
        }
        self.retry.reset();
        self.due = next(self.due, period(dev.max_fps(), 30), hub.clock.now());
        // A successful show may have yielded to a fan write. Repair changes quickly,
        // then reassert the still frame every two seconds.
        if still {
            self.last.clone_from(&self.frame);
            self.repeat = if unchanged { next(self.repeat, ms(2000), hub.clock.now()) } else { now.saturating_add(ms(150)) }.max(self.due);
        } else {
            self.repeat = Duration::ZERO;
        }
        Ok(())
    }

    pub fn tick(&mut self, ctx: &Frame<'_>) {
        let result = attempt(|| self.draw(ctx)).unwrap_or_else(|| Err(DeviceError::bad_reply("Lighting worker failed.")));
        if let Err(e) = result
            && !ctx.run.stop.is_requested()
        {
            ctx.hub.log.problem(&format!("Lights of {} {:?} - {e}", self.name, e.fault));
            self.close(true, ctx.hub);
        }
        let mut lamps = lock(&ctx.hub.lamps);
        if lamps.get(&self.id) != self.report.as_ref() {
            match &self.report {
                Some(report) => _ = lamps.insert(self.id.clone(), report.clone()),
                None => {
                    lamps.remove(&self.id);
                    lock(&ctx.hub.stream).forget(&self.id);
                }
            }
        }
    }

    /// Until the run ends.
    fn shine(&mut self, hub: &Hub, effects: &dyn LightingEngine, run: &Run) {
        let timer = Timer::new();
        while !run.stop.is_requested() && !self.is_gone {
            let now = hub.clock.now();
            if matches!(self.source, Source::Family(_)) && !self.was_there && self.parent.is_none() && !self.retry.ready(now) {
                // No frames, settings or sensors are needed during a cold probe's backoff.
                run.stop.wait(SECOND);
                continue;
            }
            let config = lock(&hub.settings).config.clone();
            let sample = hub.sensors();
            self.tick(&Frame { hub, run, effects, config: &config.lighting, sensors: &sample.sensors, now });
            let is_ready = self.device.is_some() && self.retry.ready(now) && !self.generation.as_ref().is_some_and(|g| g.lost.load(SeqCst));
            let due = if is_ready { self.due.min(now.saturating_add(ms(100))) } else { now.saturating_add(ms(100)) };
            timer.pause(due.saturating_sub(hub.clock.now()), &run.stop, run.event.as_ref());
        }
        if self.is_gone {
            hub.log.event(&format!("{} is no longer there.", self.name));
        } else {
            run.cleanup.wait(ms(2000));
        }
        self.close(false, hub);
        lock(&hub.lamps).remove(&self.id);
        lock(&hub.stream).forget(&self.id);
    }
}

/// Small leases let lighting return to the saved effect even if the client crashes.
#[derive(Default)]
pub(crate) struct Stream {
    frames: BTreeMap<(String, String), (Duration, Vec<Rgb>)>,
}

impl Stream {
    pub fn push(&mut self, device: String, zone: String, pixels: Vec<Rgb>, now: Duration) -> bool {
        self.frames.retain(|_, (until, _)| *until > now);
        let key = (device, zone);
        if self.frames.len() >= 256 && !self.frames.contains_key(&key) {
            return false;
        }
        self.frames.insert(key, (now.saturating_add(ms(3000)), pixels));
        true
    }

    pub fn forget(&mut self, id: &str) {
        self.frames.retain(|(device, _), _| device != id);
    }

    pub fn apply(&self, id: &str, zones: &[nocue_core::device::LedZone], config: &LightingConfig, now: Duration, out: &mut [Rgb]) {
        if !config.enabled || self.frames.is_empty() {
            return;
        }
        let brightness = f64::from(config.brightness.min(100)) / 100.;
        for ((device, name), (until, pixels)) in &self.frames {
            if device == id
                && *until > now
                && let Some(z) = zones.iter().find(|z| &z.id == name && z.count == pixels.len())
                && let Some(dst) = out.get_mut(z.offset..z.offset.saturating_add(z.count))
            {
                for (target, pixel) in dst.iter_mut().zip(pixels) {
                    *target = pixel.scale(brightness);
                }
            }
        }
    }
}

pub(crate) struct Frame<'a> {
    pub hub: &'a Hub,
    pub run: &'a Run,
    pub effects: &'a dyn LightingEngine,
    pub config: &'a LightingConfig,
    pub sensors: &'a SensorSnapshot,
    pub now: Duration,
}

/// Starts a thread for whatever has lights.
pub(crate) struct Lights {
    pub hub: Arc<Hub>,
    pub families: Vec<Arc<dyn Family<dyn LightingDevice>>>,
    pub effects: Arc<dyn LightingEngine>,
    /// By device. One that is stuck in its driver stays here until it comes back, and until then nobody else touches that device.
    pub threads: BTreeMap<String, JoinHandle<()>>,
}

impl Lights {
    pub fn work(&mut self, run: &Arc<Run>) {
        let mut due = Duration::ZERO;
        while !run.stop.is_requested() {
            let coolers: Vec<_> = lock(&self.hub.lights).keys().cloned().collect();
            for id in coolers {
                self.light(run, id.clone(), || Lamp::of_cooler(id));
            }
            if self.hub.clock.now() >= due {
                for family in self.families.clone() {
                    let found = family.find().unwrap_or_else(|e| {
                        self.hub.log.problem(&format!("Looking for lights of the kind {} {:?} - {e}", family.name(), e.fault));
                        vec![]
                    });
                    for found in found {
                        // The fixed id "memory" contains no serial or location and also occurs in ordinary log messages.
                        if found.id.contains(':') {
                            self.hub.log.keep_out(&found.id);
                        }
                        self.light(run, found.id.clone(), || Lamp::of(family.clone(), found));
                    }
                }
                due = self.hub.clock.now().saturating_add(ms(2000));
            }
            run.stop.wait(ms(200));
        }
    }

    fn light(&mut self, run: &Arc<Run>, id: String, lamp: impl FnOnce() -> Lamp) {
        if self.threads.get(&id).is_some_and(|thread| !thread.is_finished()) {
            return;
        }
        let (mut lamp, hub, effects, run) = (lamp(), self.hub.clone(), self.effects.clone(), run.clone());
        let running = self.hub.devices_running.clone();
        match spawn("lights", move || {
            let _running = running;
            lamp.shine(&hub, &*effects, &run)
        }) {
            Ok(thread) => _ = self.threads.insert(id, thread),
            Err(e) => self.hub.log.problem(&format!("Windows has no thread for some of the lights. {e}")),
        }
    }
}
