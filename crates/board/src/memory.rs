// SPDX-License-Identifier: GPL-3.0-or-later
// OpenRGB, Controllers/CorsairDRAMController/{CorsairDRAMController.cpp,CorsairDRAMDevices.h,CorsairDRAMDevices.cpp}
// (GPL-2.0-or-later), device info, models, LED counts and order.
// OpenLinkHub, src/devices/memory/memory.go (GPL-3.0-or-later), direct packet lengths and CRC.
use std::{
    sync::{Arc, Mutex, PoisonError, TryLockError},
    time::{Duration, Instant},
};

use nocue_core::{
    color::Rgb,
    device::{Device, DeviceError, DeviceIdentity, DeviceResult, Family, Fault, Found, LedShape, LedZone, LightingDevice},
    limit::{Limit, Stop},
    option::Options,
    store::{Log, NoLog},
};

use crate::{
    inventory::{Inventory, inventory},
    models::Layout,
    pawn::{
        bus::{Address, Bus, Controller, Probe, crc8},
        memory_driver_installed,
    },
};

const NAME: &str = "Corsair memory";
const ID: &str = "memory";
const ERROR_LIMIT: u8 = 3;
const FPS: u32 = 20;
// The host schedules 50 ms slots. A little timer jitter must not halve the frame rate.
const MIN_GAP: Duration = Duration::from_micros(750_000 / FPS as u64);

pub struct MemoryConnector {
    installed: fn() -> bool,
    inventory: fn() -> Inventory,
    log: Arc<dyn Log>,
}

impl Default for MemoryConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryConnector {
    pub fn new() -> Self {
        Self::with_log(Arc::new(NoLog))
    }

    pub fn with_log(log: Arc<dyn Log>) -> Self {
        Self { installed: memory_driver_installed, inventory, log }
    }
}

impl Family<dyn LightingDevice> for MemoryConnector {
    fn name(&self) -> &str {
        NAME
    }

    fn find(&self) -> DeviceResult<Vec<Found>> {
        if !(self.installed)() {
            return Ok(Vec::new());
        }
        // Windows caches the SMBIOS table. Only open may check the controller itself.
        Ok(vec![Found { id: ID.into(), name: NAME.into(), parent: None, is_tested: (self.inventory)().tested_kit }])
    }

    fn open(&self, id: &str, _options: &Options, limit: &Limit) -> DeviceResult<Option<Arc<dyn LightingDevice>>> {
        limit.check()?;
        if id != ID {
            return Ok(None);
        }
        let Some(bus) = Bus::open(limit)? else { return Ok(None) };
        limit.check()?;
        Ok(scan_with_log(bus, (self.inventory)(), limit, self.log.clone())?.map(|device| Arc::new(device) as Arc<dyn LightingDevice>))
    }
}

impl Layout {
    // CorsairDRAMController.cpp, SetColorsPerLED and memory.go, transfer.
    fn packet<'a>(self, colors: &[Rgb], buffer: &'a mut [u8; 38]) -> &'a [u8] {
        let count = self.count();
        let end = 1 + 3 * count;
        buffer[0] = count as u8;
        let (pixels, _) = buffer[1..end].as_chunks_mut::<3>();
        for (pixel, color) in pixels.iter_mut().zip(colors) {
            *pixel = [color.r, color.g, color.b];
        }
        if matches!(self, Self::TwelveReversed) {
            pixels.reverse();
        }
        buffer[end] = crc8(&buffer[..end]);
        &buffer[..=end]
    }
}

struct Strip {
    controller: Controller,
    last_sent: Option<Instant>,
    previous: Vec<Rgb>,
    failures: u8,
    retry: Option<(Instant, Duration)>,
}

struct State {
    bus: Bus,
    strips: Vec<Strip>,
    last_attempt: Option<Instant>,
    inventory: Inventory,
    pending: Vec<Pending>,
}

struct Pending {
    address: Address,
    last: Instant,
    delay: Duration,
}

struct Memory {
    identity: DeviceIdentity,
    zones: Vec<LedZone>,
    count: usize,
    closed: Stop,
    state: Mutex<Option<State>>,
    log: Arc<dyn Log>,
}

fn identify(bus: &mut Bus, address: Address, inventory: Inventory, limit: &Limit) -> DeviceResult<Option<Probe>> {
    let mut recognized = false;
    for _ in 0..3 {
        match bus.probe(address, inventory, limit) {
            Ok(Some(Probe::Unreadable)) => recognized = true,
            Ok(None) if recognized => {}
            Err(e) if e.fault == Fault::BadReply => {}
            result => return result,
        }
    }
    if recognized { Ok(Some(Probe::Unreadable)) } else { Err(DeviceError::bad_reply("Could not identify the memory lights.")) }
}

fn scan_with_log(mut bus: Bus, inventory: Inventory, limit: &Limit, log: Arc<dyn Log>) -> DeviceResult<Option<Memory>> {
    let mut strips = Vec::new();
    let mut pending = Vec::new();
    let mut zones = Vec::new();
    let mut versions = Vec::new();
    let mut count = 0;
    let mut index = 0;
    for address in Address::all(inventory) {
        limit.check()?;
        let Some(probe) = identify(&mut bus, address, inventory, limit)? else { continue };
        index += 1;
        let Probe::Ready(controller) = probe else {
            if probe == Probe::Unreadable {
                log.problem(&format!("Could not read the lights on DIMM {index}."));
                pending.push(Pending { address, last: Instant::now(), delay: Duration::from_secs(5) });
            }
            continue;
        };
        let layout = controller.model.layout;
        if !versions.contains(&controller.firmware) {
            versions.push(controller.firmware.clone());
        }
        zones.push(LedZone {
            id: format!("dimm{index}"),
            name: format!("DIMM {index} · {}", controller.model.name),
            places: Vec::new(),
            shape: LedShape::Strip,
            offset: count,
            count: layout.count(),
        });
        strips.push(Strip { controller, last_sent: None, previous: Vec::with_capacity(layout.count()), failures: 0, retry: None });
        count += layout.count();
    }
    limit.check()?;
    if strips.is_empty() {
        return Ok(None);
    }
    Ok(Some(Memory {
        identity: DeviceIdentity {
            id: ID.into(),
            name: NAME.into(),
            firmware: Some(versions.join(", ")),
            is_tested: strips.iter().all(|s| s.controller.tested),
        },
        zones,
        count,
        closed: bus.closed.clone(),
        log,
        state: Mutex::new(Some(State { bus, strips, last_attempt: None, inventory, pending })),
    }))
}

impl Device for Memory {
    fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    fn close(&self) {
        self.closed.request();
        self.state.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
}

impl LightingDevice for Memory {
    fn zones(&self) -> &[LedZone] {
        &self.zones
    }

    fn led_count(&self) -> usize {
        self.count
    }

    fn max_fps(&self) -> u32 {
        FPS
    }

    fn show(&self, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        self.show_at(frame, limit, Instant::now())
    }

    fn release(&self, limit: &Limit) -> DeviceResult<()> {
        // The last colour persists until power is removed. No volatile reset is documented.
        if self.closed.is_requested() {
            return Err(DeviceError::lost("The memory lighting controller is disconnected."));
        }
        limit.check()
    }
}

impl Memory {
    fn show_at(&self, frame: &[Rgb], limit: &Limit, now: Instant) -> DeviceResult<()> {
        let disconnected = || DeviceError::lost("The memory lighting controller is disconnected.");
        if self.closed.is_requested() {
            return Err(disconnected());
        }
        limit.check()?;
        if frame.len() != self.count {
            return Err(DeviceError::not_allowed("The number of colours does not match the memory lights."));
        }
        let mut locked = match self.state.try_lock() {
            Ok(locked) => locked,
            Err(TryLockError::WouldBlock) => return Ok(()),
            Err(TryLockError::Poisoned(_)) => return Err(disconnected()),
        };
        let State { bus, strips, last_attempt, inventory, pending } = locked.as_mut().ok_or_else(disconnected)?;
        if strips.iter().all(|s| s.failures >= ERROR_LIMIT) {
            return Err(disconnected());
        }
        if last_attempt.is_some_and(|last| now.saturating_duration_since(last) < MIN_GAP) {
            return Ok(());
        }

        for (strip, zone) in strips.iter_mut().zip(&self.zones) {
            // Zones come only from checked addresses, with at most twelve LEDs each.
            let colors = &frame[zone.offset..zone.offset + zone.count];
            if strip.retry.is_some_and(|(last, delay)| now.saturating_duration_since(last) < delay)
                || (strip.previous == colors
                    && strip.last_sent.is_some_and(|last| now.saturating_duration_since(last) < Duration::from_secs(2)))
            {
                continue;
            }
            limit.check()?;
            *last_attempt = Some(now);
            // A partially sent two-block frame invalidates the cache too.
            strip.previous.clear();
            let mut buffer = [0u8; 38];
            let packet = strip.controller.model.layout.packet(colors, &mut buffer);
            match bus.colors(&strip.controller, packet, limit) {
                Ok(()) => {
                    if strip.retry.take().is_some() {
                        self.log.event(&format!("The lights on {} are working again.", zone.name));
                    }
                    strip.previous.extend_from_slice(colors);
                    strip.last_sent = Some(now);
                    strip.failures = 0;
                }
                Err(e) if e.fault == Fault::Timeout => return limit.check(), // contention drops a frame
                Err(e) if e.fault == Fault::BadReply => {
                    strip.failures = strip.failures.saturating_add(1);
                    if strip.failures >= ERROR_LIMIT {
                        if strip.retry.is_none() {
                            self.log.problem(&format!("The lights on {} stopped responding. Trying again in five seconds.", zone.name));
                        }
                        let delay = strip.retry.map_or(Duration::from_secs(5), |(_, previous)| (previous * 2).min(Duration::from_secs(60)));
                        strip.retry = Some((now, delay));
                    }
                }
                Err(e) => return Err(e),
            }
        }
        if strips.iter().all(|s| s.failures >= ERROR_LIMIT) {
            return Err(disconnected());
        }
        // The host owns a fixed frame layout until it opens the lights again.
        // Ask it to rebuild the layout only after a previously unreadable DIMM
        // passes full identity checks, never on a timer alone.
        if let Some(probe) = pending.iter_mut().find(|probe| now.saturating_duration_since(probe.last) >= probe.delay) {
            probe.last = now;
            probe.delay = (probe.delay * 2).min(Duration::from_secs(60));
            match bus.probe(probe.address, *inventory, limit) {
                Ok(Some(Probe::Ready(_))) => return Err(DeviceError::lost("A memory module is responding again. Reopening the lights.")),
                Err(e) if e.fault == Fault::Timeout => return limit.check(),
                Err(e) if e.fault != Fault::BadReply => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
