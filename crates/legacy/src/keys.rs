// SPDX-License-Identifier: GPL-3.0-or-later
// Passing key assignments. OpenLinkHub src/devices/{k55,k68rgb,k70rgbRF,k95platinum}/<model>.go
// setupPerformance, setupKeyAssignment, setKeyControl, backendListener and triggerKeyAssignment.
// src/devices/{m65prorgb,scimitarrgb,nightswordrgb,ironclaw,...}/<model>.go setSoftwareMode,
// writeKeyAssignmentData, toggleDPI, updateMouseDPI and backendListener (GPL-3.0-or-later).
use crate::{
    Handle, Peripheral,
    bindings::{Action, Bindings},
    bounded,
    layout::Map,
    lights, lock,
    model::{Block, Keyboard, Model},
    options,
    wire::{Info, Session, cleanup, gone},
};
use nocue_core::{
    color::Rgb,
    device::{DeviceError, DeviceResult, Fault},
    hid::HidConnection,
    key::{KeyChange, KeyDevice, KeyEvent, KeyInfo},
    limit::{Limit, Stop},
    option::{DeviceOption, OptionKind, OptionValue},
};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::{
        Mutex, Weak,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const LEASE: Duration = Duration::from_secs(2);
const INPUT_WAIT: Duration = Duration::from_millis(12);

#[derive(Default)]
pub(crate) struct KeyState {
    wanted: BTreeSet<String>,
    until: Option<Instant>,
    held: u32,
    sniper: bool,
    pending: VecDeque<KeyEvent>,
    frame: Vec<Rgb>,
}

impl KeyState {
    pub fn forget(&mut self) {
        self.wanted.clear();
        self.until = None;
    }

    fn expire(&mut self) -> bool {
        if self.until.is_some_and(|end| end <= Instant::now()) {
            self.until = None;
            true
        } else {
            false
        }
    }
}

pub(crate) struct Controls {
    pub bindings: Bindings,
    input: Mutex<Box<dyn HidConnection>>,
    path: String,
    stop: Stop,
    // Only presses already handed to the app need a matching release after an unplug.
    delivered: AtomicU32,
    // An odd generation is listening. Ignore reads that span a change of mode.
    generation: AtomicU64,
}

impl Controls {
    pub fn new(input: Box<dyn HidConnection>, model: Model, status: &Info, map: &Map, limit: &Limit) -> DeviceResult<Self> {
        if let Block::KeyboardControls(kb) = model.block
            && (status.layout > 2 || matches!(kb, Keyboard::K55 | Keyboard::Rapid) && status.iso)
        {
            return Err(DeviceError::bad_reply("This keyboard layout has no verified button map."));
        }
        let c = Self {
            bindings: Bindings::new(model, status.iso, map),
            path: input.info().path.clone(),
            input: Mutex::new(input),
            stop: Stop::new(),
            delivered: AtomicU32::new(0),
            generation: AtomicU64::new(0),
        };
        // An inaccessible input handle must fail before any takeover.
        let _ = c.read(&limit.at_most(INPUT_WAIT), 0)?;
        limit.check()?;
        Ok(c)
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn forget(&self) {
        self.delivered.store(0, Ordering::Release);
    }

    fn deliver(&self, event: KeyEvent) -> KeyEvent {
        let bit = 1 << event.key;
        match event.change {
            KeyChange::Down => {
                self.delivered.fetch_or(bit, Ordering::AcqRel);
            }
            KeyChange::Up => {
                self.delivered.fetch_and(!bit, Ordering::AcqRel);
            }
            KeyChange::Clicked => {}
        }
        event
    }

    fn last_release(&self) -> Option<KeyEvent> {
        for key in 0..self.bindings.info.len() {
            let bit = 1 << key;
            if self.delivered.fetch_and(!bit, Ordering::AcqRel) & bit != 0 {
                return Some(KeyEvent { key, change: KeyChange::Up });
            }
        }
        None
    }

    fn read(&self, limit: &Limit, generation: u64) -> DeviceResult<Option<u32>> {
        let input = bounded(&self.input, limit)?;
        if self.generation.load(Ordering::Acquire) != generation {
            return Ok(None);
        }
        let mut packet = [0; 65];
        let size = input.info().input_len;
        match input.read(&mut packet, limit) {
            Err(e) if e.fault == Fault::Timeout => Ok(None),
            Err(e) => Err(e),
            Ok(n) if n == size && packet[0] == 3 => Ok(Some(self.bindings.pressed(&packet[..n]))),
            Ok(n) if n > 0 && n <= size && matches!(packet[0], 1 | 2) => Ok(None),
            Ok(_) => Err(DeviceError::bad_reply("Unexpected button report.")),
        }
    }

    pub fn listen(&self, device: Weak<Peripheral>) -> DeviceResult<()> {
        thread::Builder::new()
            .name("NXP buttons".into())
            .spawn(move || {
                while let Some(dev) = device.upgrade() {
                    let Some(c) = &dev.controls else { break };
                    if c.stop.is_requested() {
                        break;
                    }
                    let generation = c.generation.load(Ordering::Acquire);
                    if generation % 2 == 0 {
                        c.stop.wait(INPUT_WAIT);
                        continue;
                    }
                    let start = Instant::now();
                    let pressed = c.read(&Limit::new(INPUT_WAIT, &c.stop), generation);
                    if c.stop.is_requested() {
                        break;
                    }
                    if dev.buttons(c, generation, pressed).is_err() {
                        dev.shutdown();
                        break;
                    }
                    // Some backends return immediately when their queue is empty.
                    if start.elapsed() < Duration::from_millis(1) {
                        c.stop.wait(Duration::from_millis(1));
                    }
                }
            })
            .map_err(|_| DeviceError::lost("Could not start listening for buttons."))?;
        Ok(())
    }

    fn end(&self) {
        if self.generation.load(Ordering::Acquire) % 2 == 1 {
            self.generation.fetch_add(1, Ordering::AcqRel);
        }
    }
}

fn value<'a>(settings: &'a [DeviceOption], id: &str) -> Option<&'a OptionValue> {
    settings.iter().find(|o| o.id == id).map(|o| &o.value)
}
fn brightness(settings: &[DeviceOption]) -> &'static str {
    match value(settings, "profile") {
        Some(OptionValue::Number(1)) => "brightness1",
        Some(OptionValue::Number(2)) => "brightness2",
        Some(OptionValue::Number(3)) => "brightness3",
        _ => "brightness",
    }
}

impl Peripheral {
    pub(crate) fn check_input(&self) -> DeviceResult<()> {
        if self.controls.as_ref().is_some_and(|c| c.stop.is_requested()) {
            return Err(gone());
        }
        Ok(())
    }
    pub(crate) fn shutdown(&self) {
        if let Some(c) = &self.controls {
            c.stop.request();
        }
        self.link.close();
        if let Some(c) = &self.controls {
            lock(&c.input).close();
        }
    }

    pub(crate) fn give_back(&self, s: &mut Session<'_>, limit: &Limit) -> DeviceResult<()> {
        if let Some(c) = &self.controls {
            c.end();
            let keys = &mut s.state.keys;
            keys.sniper = false;
            keys.held = 0;
            keys.frame.clear();
            keys.pending.clear();
            let held = c.delivered.load(Ordering::Acquire);
            for key in 0..c.bindings.info.len() {
                if held & (1 << key) != 0 {
                    keys.pending.push_back(KeyEvent { key, change: KeyChange::Up });
                }
            }
        }
        if let Err(e) = s.release(limit) {
            if !e.is_lost() {
                let _ = s.release(&cleanup());
            }
            return Err(e);
        }
        Ok(())
    }

    fn expire(&self, c: &Controls, s: &mut Session<'_>, limit: &Limit) -> DeviceResult<()> {
        if s.state.keys.expire() && (c.bindings.needs_hands() || !s.state.keys.wanted.is_empty()) {
            c.forget();
            self.give_back(s, limit)?;
        }
        Ok(())
    }

    fn assign(&self, c: &Controls, s: &mut Session<'_>, settings: &[DeviceOption], limit: &Limit) -> DeviceResult<()> {
        let keyboard = self.link.model.class() == 0xc0;
        let k55 = self.link.model.block == Block::KeyboardControls(Keyboard::K55);
        if keyboard {
            let mode = if value(settings, "lock") == Some(&OptionValue::Switch(true)) {
                0xa1
            } else if k55 {
                0xa0
            } else {
                0
            };
            s.send(&[7, 0x48, mode], limit)?;
        }
        let none = BTreeSet::new();
        let keys = &s.state.keys;
        let taken = if keys.until.is_some() { &keys.wanted } else { &none };
        for packet in c.bindings.packets(keyboard, taken) {
            s.send(&packet, limit)?;
        }
        // K55 setKeyControl misses its last packet in OLH. Its lock is already in the ordinary map.
        if keyboard && !k55 {
            s.send(&[7, 0x40, 1, 0, 96, 0xc0], limit)?;
        }
        Ok(())
    }

    fn activate(&self, c: &Controls, s: &mut Session<'_>, settings: &[DeviceOption], limit: &Limit) -> DeviceResult<()> {
        if c.generation.load(Ordering::Acquire) % 2 == 1 {
            return Ok(());
        }
        // A previous handback may have timed out.
        s.release(limit)?;
        bounded(&c.input, limit)?.discard_input()?;
        s.state.active = true;
        c.generation.fetch_add(1, Ordering::AcqRel);
        s.send(&[7, 4, 2], limit)?;
        self.assign(c, s, settings, limit)?;
        for item in settings.iter().filter(|o| o.id.starts_with("dpi") || matches!(o.id.as_str(), "stage" | "snap" | "lift")) {
            s.send(&options::packet(self.link.model, settings, item)?, limit)?;
        }
        Ok(())
    }

    pub(crate) fn frame(&self, s: &mut Session<'_>, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        let Some(c) = &self.controls else { return s.show(&self.map.slots, frame, limit) };
        self.expire(c, s, limit)?;
        if c.bindings.needs_hands() && s.state.keys.until.is_none() {
            return Ok(());
        }
        let settings = lock(&self.settings).clone();
        self.activate(c, s, &settings, limit)?;
        if s.state.keys.frame.is_empty() {
            lights::start(self.link.model, &mut |p| s.send(p, limit))?;
        }
        s.state.keys.frame.clear();
        s.state.keys.frame.extend_from_slice(frame);
        self.paint(s, &settings, limit)?;
        limit.check()
    }

    fn paint(&self, s: &mut Session<'_>, settings: &[DeviceOption], limit: &Limit) -> DeviceResult<()> {
        let mut frame = s.state.keys.frame.clone();
        if frame.is_empty() {
            return Ok(());
        }
        if let Some(OptionValue::Switch(on)) = value(settings, "lock")
            && let Some(index) = self.map.slots.iter().position(|&slot| slot == 8)
        {
            frame[index] = if *on { Rgb::new(255, 255, 255) } else { Rgb::BLACK };
        }
        if let Some(OptionValue::Number(n)) = value(settings, "profile")
            && let Some(index) = self.map.slots.iter().position(|&slot| slot == 125)
        {
            frame[index] = match n {
                1 => Rgb::new(255, 0, 0),
                2 => Rgb::new(255, 255, 255),
                _ => Rgb::new(0, 0, 255),
            };
        }
        if let Some(zone) = self.map.zones.iter().find(|z| z.id == "dpi")
            && let Some(OptionValue::Number(n)) = value(settings, "stage")
        {
            let stage = if s.state.keys.sniper { 0 } else { *n };
            if let Some(OptionValue::Color(color)) = value(settings, &format!("color{stage}")) {
                frame[zone.offset] = *color;
            }
        }
        if let Some(OptionValue::Number(n)) = value(settings, brightness(settings)) {
            for p in &mut frame {
                *p = p.scale(f64::from(*n) / 100.0);
            }
        }
        s.show(&self.map.slots, &frame, limit)
    }

    pub(crate) fn change(&self, s: &mut Session<'_>, settings: &[DeviceOption], item: &DeviceOption, limit: &Limit) -> DeviceResult<()> {
        if item.id == "polling" {
            let actual = options::polling_value(s.info(limit)?.period)
                .ok_or_else(|| DeviceError::bad_reply("The device did not report its polling rate."))?;
            if actual != item.value {
                self.give_back(s, limit)?;
                s.polling(&options::packet(self.link.model, settings, item)?, limit)?;
            }
            return Ok(());
        }
        if let Some(c) = &self.controls {
            self.expire(c, s, limit)?;
            // Stage changes made while sniping take effect on release.
            if !item.is_kept && (!s.state.active || item.id == "stage" && s.state.keys.sniper) {
                return Ok(());
            }
            if item.id == "lock" {
                self.assign(c, s, settings, limit)?;
            }
        }
        if !options::local(&item.id) {
            s.send(&options::packet(self.link.model, settings, item)?, limit)?;
        }
        if options::local(&item.id) || item.id == "stage" || item.id.starts_with("color") {
            self.paint(s, settings, limit)?;
        }
        Ok(())
    }

    fn buttons(&self, c: &Controls, generation: u64, pressed: DeviceResult<Option<u32>>) -> DeviceResult<()> {
        if c.generation.load(Ordering::Acquire) != generation {
            return Ok(());
        }
        let mut s = self.link.input_session(&Limit::new(LEASE, &c.stop))?;
        if c.generation.load(Ordering::Acquire) != generation {
            return Ok(());
        }
        let limit = cleanup();
        self.expire(c, &mut s, &limit)?;
        if !s.state.active {
            return Ok(());
        }
        let Some(mask) = pressed? else { return Ok(()) };
        let previous = s.state.keys.held;
        s.state.keys.held = mask;
        for (index, (binding, key)) in c.bindings.bindings.iter().zip(&c.bindings.info).enumerate() {
            let bit = 1 << index;
            let down = mask & bit != 0;
            if (mask ^ previous) & bit == 0 && !(down && key.is_dial) {
                continue;
            }
            let state = &mut s.state.keys;
            let custom = state.until.is_some() && state.wanted.contains(&key.id);
            if custom || key.usual.is_some() {
                let click = key.is_dial || !custom && binding.action == Action::Side;
                if click && !down {
                    continue;
                }
                if state.pending.len() >= 128 {
                    return Err(DeviceError::lost("The app could not keep up with the buttons."));
                }
                let change = if click {
                    KeyChange::Clicked
                } else if down {
                    KeyChange::Down
                } else {
                    KeyChange::Up
                };
                state.pending.push_back(KeyEvent { key: index, change });
            } else if down || binding.action == Action::Sniper {
                self.perform(&mut s, binding.action, down, &limit)?;
            }
        }
        Ok(())
    }

    fn perform(&self, s: &mut Session<'_>, action: Action, down: bool, limit: &Limit) -> DeviceResult<()> {
        if action == Action::Native {
            return Ok(());
        }
        let mut settings = lock(&self.settings).clone();
        if action == Action::Sniper {
            let Some(OptionValue::Number(stage)) = value(&settings, "stage") else { return Err(options::invalid()) };
            s.state.keys.sniper = down;
            s.send(&[7, 0x13, 2, 0, if down { 0 } else { *stage as u8 }], limit)?;
            return self.paint(s, &settings, limit);
        }
        let id = match action {
            Action::Brightness(_) => brightness(&settings),
            Action::Lock => "lock",
            Action::Profile => "profile",
            _ => "stage",
        };
        let item = settings.iter_mut().find(|o| o.id == id).ok_or_else(options::invalid)?;
        match (&mut item.value, &item.kind) {
            (OptionValue::Switch(on), OptionKind::Switch) => *on = !*on,
            (OptionValue::Number(n), OptionKind::Number { min, max, .. }) => {
                *n = match action {
                    Action::Brightness(step) if *n + i32::from(step) <= *max => *n + i32::from(step),
                    Action::Brightness(_) => 0,
                    Action::Up => (*n + 1).min(*max),
                    Action::Down => (*n - 1).max(*min),
                    _ if *n == *max => *min,
                    _ => *n + 1,
                };
            }
            _ => return Err(options::invalid()),
        }
        let item = item.clone();
        self.change(s, &settings, &item, limit)?;
        *lock(&self.settings) = settings;
        Ok(())
    }
}

impl KeyDevice for Handle {
    fn keys(&self) -> &[KeyInfo] {
        self.controls.as_ref().map_or(&[], |c| c.bindings.info.as_slice())
    }
    fn needs_hands(&self) -> bool {
        self.controls.as_ref().is_some_and(|c| c.bindings.needs_hands())
    }
    fn take_keys(&self, ids: &BTreeSet<String>, limit: &Limit) -> DeviceResult<()> {
        let mut s = self.session(limit)?;
        if ids.iter().any(|id| !self.keys().iter().any(|k| &k.id == id)) {
            return Err(DeviceError::not_allowed("Only the extra buttons listed for this device can be assigned."));
        }
        if s.state.keys.wanted != *ids || ids.is_empty() && self.needs_hands() {
            s.state.keys.forget();
            if let Err(e) = self.give_back(&mut s, limit) {
                let _ = self.give_back(&mut s, &cleanup());
                return Err(e);
            }
            s.state.keys.wanted.clone_from(ids);
        }
        Ok(())
    }
    fn next_key(&self, limit: &Limit) -> DeviceResult<Option<KeyEvent>> {
        let c = self.controls.as_ref().ok_or_else(gone)?;
        let mut start = true;
        loop {
            let mut s = match self.session(limit) {
                Err(e) if e.fault == Fault::Timeout => return Ok(None),
                Err(e) if e.is_lost() && !self.closed.load(Ordering::Acquire) => {
                    return c.last_release().map(Some).ok_or(e);
                }
                result => result?,
            };
            if let Err(e) = self.expire(c, &mut s, limit) {
                let _ = self.give_back(&mut s, &cleanup());
                return Err(e);
            }
            if start {
                start = false;
                let resuming = s.state.keys.until.is_none();
                s.state.keys.until = Some(Instant::now() + LEASE);
                if !s.state.keys.wanted.is_empty() && (!s.state.active || resuming) {
                    let settings = lock(&self.settings).clone();
                    if let Err(e) = self.give_back(&mut s, limit).and_then(|()| self.activate(c, &mut s, &settings, limit)) {
                        let _ = self.give_back(&mut s, &cleanup());
                        s.state.keys.until = None;
                        return if e.fault == Fault::Timeout { Ok(None) } else { Err(e) };
                    }
                }
            }
            if let Some(event) = s.state.keys.pending.pop_front() {
                return Ok(Some(c.deliver(event)));
            }
            if s.state.keys.until.is_none() {
                return Ok(None);
            }
            drop(s);
            c.stop.wait(limit.remaining().min(Duration::from_millis(4)));
        }
    }
}
