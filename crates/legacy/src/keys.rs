// SPDX-License-Identifier: GPL-3.0-or-later
// Passing key assignments. OpenLinkHub src/devices/{k55,k65rgb,k65rgbRF,k68rgb,k70rgb,k70rgbRF,
// k70lux,k70luxrgb,k70mk2,k95,k95platinum,strafergb,strafergbmk2}/<model>.go
// setupPerformance, setupKeyAssignment, setKeyControl, backendListener and triggerKeyAssignment.
// src/devices/{m65prorgb,scimitarrgb,nightswordrgb,ironclaw,darkcorergbseWU,darkcorergbseW,darkcorergbsesongle,...}/<model>.go setSoftwareMode,
// writeKeyAssignmentData, toggleDPI, updateMouseDPI and backendListener (GPL-3.0-or-later).
// First generation report ID boundary from ckb-next src/daemon/{keymap.c,usb.h,nxp_proto.h}
// (GPL-2.0-only, protocol facts only).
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
    dark_core: bool,
    input: Mutex<Box<dyn HidConnection>>,
    path: String,
    stop: Stop,
    // Only presses already handed to the app need a matching release after an unplug.
    delivered: AtomicU32,
    // An odd generation is listening. Ignore reads that span a change of mode.
    generation: AtomicU64,
}

enum Input {
    Buttons(u32),
    Status,
}

impl Controls {
    pub fn check_model(model: Model, status: &Info) -> DeviceResult<()> {
        // Early firmware on these boards has no report ID. The first byte of a
        // typing bitmap could look like report 03. Keep independent lighting only.
        if matches!(model.block, Block::OptionalKeyboard(_)) && status.revision < 0x0130 {
            return Err(DeviceError::bad_reply("This keyboard uses an older button report."));
        }
        if let Some(kb) = model.keyboard()
            && (status.layout > 1 || (matches!(kb, Keyboard::K55 | Keyboard::Rapid) || model.pid == 0x1b33) && status.iso)
        {
            return Err(DeviceError::bad_reply("This keyboard layout has no verified button map."));
        }
        Ok(())
    }

    pub fn new(input: Box<dyn HidConnection>, model: Model, status: &Info, map: &Map, limit: &Limit) -> DeviceResult<Self> {
        let c = Self {
            bindings: Bindings::new(model, status.iso, map),
            dark_core: model.dark_core(),
            path: input.info().path.clone(),
            input: Mutex::new(input),
            stop: Stop::new(),
            delivered: AtomicU32::new(0),
            generation: AtomicU64::new(0),
        };
        // An inaccessible input handle must fail before any takeover.
        if let Err(e) = c.read(&limit.at_most(INPUT_WAIT), 0).and_then(|_| limit.check()) {
            lock(&c.input).close();
            return Err(e);
        }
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

    fn read(&self, limit: &Limit, generation: u64) -> DeviceResult<Option<Input>> {
        let input = bounded(&self.input, limit)?;
        if self.generation.load(Ordering::Acquire) != generation {
            return Ok(None);
        }
        let mut packet = [0; 65];
        let size = input.info().input_len;
        match input.read(&mut packet, limit) {
            Err(e) if e.fault == Fault::Timeout => Ok(None),
            Err(e) => Err(e),
            Ok(n) if n == size && packet[0] == 3 => Ok(Some(Input::Buttons(self.bindings.pressed(&packet[..n])))),
            Ok(n) if n == size && packet[0] == 4 && self.dark_core => Ok(Some(Input::Status)),
            Ok(n) if n > 0 && n <= size && matches!(packet[0], 1 | 2) => Ok(None),
            Ok(_) => Err(DeviceError::bad_reply("Unexpected button report.")),
        }
    }

    pub fn listen(&self, device: Weak<Peripheral>) -> DeviceResult<()> {
        thread::Builder::new()
            .name("NXP buttons".into())
            .spawn(move || {
                while let Some(dev) = device.upgrade() {
                    let Some(c) = dev.controls.get() else { break };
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

fn stage_id(model: Model, settings: &[DeviceOption]) -> &'static str {
    match (model.dark_core(), value(settings, "profile")) {
        (true, Some(OptionValue::Number(2))) => "stage2",
        (true, Some(OptionValue::Number(3))) => "stage3",
        _ => "stage",
    }
}

fn stage(model: Model, settings: &[DeviceOption]) -> DeviceResult<u8> {
    let Some(OptionValue::Number(n)) = value(settings, stage_id(model, settings)) else { return Err(options::invalid()) };
    u8::try_from(*n).map_err(|_| options::invalid())
}

impl Peripheral {
    pub(crate) fn check_input(&self) -> DeviceResult<()> {
        if self.controls.get().is_some_and(|c| c.stop.is_requested()) {
            return Err(gone());
        }
        Ok(())
    }
    pub(crate) fn shutdown(&self) {
        if let Some(c) = self.controls.get() {
            c.stop.request();
        }
        self.link.close();
        if let Some(c) = self.controls.get() {
            lock(&c.input).close();
        }
    }

    pub(crate) fn give_back(&self, s: &mut Session<'_>, limit: &Limit) -> DeviceResult<()> {
        s.state.frame.clear();
        if let Some(c) = self.controls.get() {
            c.end();
            let keys = &mut s.state.keys;
            keys.sniper = false;
            keys.held = 0;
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
                let mut flags = 0xa1;
                for (id, bit) in [("lock.alt_tab", 2), ("lock.alt_f4", 4), ("lock.shift_tab", 8)] {
                    if value(settings, id) == Some(&OptionValue::Switch(true)) {
                        flags |= bit;
                    }
                }
                flags
            } else if k55 {
                0xa0
            } else {
                0
            };
            s.send(&[7, 0x48, mode], limit)?;
        }
        let none = BTreeSet::new();
        let keys = &s.state.keys;
        let taken = if keys.until.is_some_and(|end| end > Instant::now()) { &keys.wanted } else { &none };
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
        s.require_mouse(limit)?;
        bounded(&c.input, limit)?.discard_input()?;
        s.state.active = true;
        c.generation.fetch_add(1, Ordering::AcqRel);
        s.send(&[7, 4, 2], limit)?;
        self.assign(c, s, settings, limit)?;
        for item in settings.iter().filter(|o| o.id.starts_with("dpi") || matches!(o.id.as_str(), "stage" | "snap" | "lift")) {
            if self.link.model.dark_core() && item.id == "stage" {
                s.send(&[7, 0x13, 2, 0, stage(self.link.model, settings)?], limit)?;
                continue;
            }
            s.send(&options::packet(self.link.model, settings, item)?, limit)?;
        }
        limit.check()
    }

    pub(crate) fn resume_mouse(&self, s: &mut Session<'_>, limit: &Limit) -> DeviceResult<()> {
        if let Some(c) = self.controls.get()
            && self.link.model.dark_core()
            && !s.state.active
        {
            let settings = lock(&self.settings).clone();
            if value(&settings, "software") == Some(&OptionValue::Switch(true))
                && let Err(e) = self.activate(c, s, &settings, limit)
            {
                let _ = self.give_back(s, &cleanup());
                return Err(e);
            }
        }
        Ok(())
    }

    pub(crate) fn frame(&self, s: &mut Session<'_>, frame: &[Rgb], limit: &Limit) -> DeviceResult<()> {
        if let Some(c) = self.controls.get() {
            self.expire(c, s, limit)?;
            if c.bindings.needs_hands() && s.state.keys.until.is_none() {
                return Ok(());
            }
        } else if !self.link.model.monochrome() {
            return s.show(&self.map.slots, frame, limit);
        }
        let settings = lock(&self.settings).clone();
        // A colour request alone must not take the extra keys on boards with an
        // independent lighting path. Only a remap or the lock option needs that.
        if let Some(c) = self.controls.get()
            && (!matches!(self.link.model.block, Block::OptionalKeyboard(_))
                || c.generation.load(Ordering::Acquire) % 2 == 1
                || s.state.keys.until.is_some() && !s.state.keys.wanted.is_empty()
                || value(&settings, "lock") == Some(&OptionValue::Switch(true)))
        {
            self.activate(c, s, &settings, limit)?;
            if s.state.frame.is_empty() {
                lights::start(self.link.model, &mut |p| s.send(p, limit))?;
            }
        }
        s.state.frame.clear();
        s.state.frame.extend_from_slice(frame);
        self.paint(s, &settings, limit)?;
        limit.check()
    }

    fn paint(&self, s: &mut Session<'_>, settings: &[DeviceOption], limit: &Limit) -> DeviceResult<()> {
        let mut frame = s.state.frame.clone();
        if frame.is_empty() {
            return Ok(());
        }
        if self.controls.get().is_some_and(|c| c.generation.load(Ordering::Acquire) % 2 == 1)
            && let Some(OptionValue::Switch(on)) = value(settings, "lock")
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
        if let Some(OptionValue::Choice(source)) = value(settings, "mono") {
            lights::monochrome(&mut frame, source);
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
        if let Some(c) = self.controls.get() {
            self.expire(c, s, limit)?;
            if self.link.model.dark_core() {
                if item.id == "software" {
                    return if item.value == OptionValue::Switch(true) {
                        self.activate(c, s, settings, limit)
                    } else {
                        self.give_back(s, limit)
                    };
                }
                if matches!(item.id.as_str(), "profile" | "stage" | "stage2" | "stage3") {
                    if s.state.active && !s.state.keys.sniper && (item.id == "profile" || item.id == stage_id(self.link.model, settings)) {
                        s.require_mouse(limit)?;
                        s.send(&[7, 0x13, 2, 0, stage(self.link.model, settings)?], limit)?;
                    }
                    return Ok(());
                }
                if s.state.active {
                    s.require_mouse(limit)?;
                }
            }
            // Stage changes made while sniping take effect on release.
            if !item.is_kept && (!s.state.active || item.id == "stage" && s.state.keys.sniper) {
                return Ok(());
            }
            if item.id.starts_with("lock.") && value(settings, "lock") != Some(&OptionValue::Switch(true)) {
                return Ok(());
            }
            if item.id == "lock" || item.id.starts_with("lock.") {
                if matches!(self.link.model.block, Block::OptionalKeyboard(_))
                    && value(settings, "lock") == Some(&OptionValue::Switch(false))
                    && (s.state.keys.wanted.is_empty() || s.state.keys.until.is_none())
                {
                    let frame = std::mem::take(&mut s.state.frame);
                    self.give_back(s, limit)?;
                    s.state.frame = frame;
                    return self.paint(s, settings, limit);
                }
                if c.generation.load(Ordering::Acquire) % 2 == 0 {
                    self.activate(c, s, settings, limit)?;
                    lights::start(self.link.model, &mut |p| s.send(p, limit))?;
                } else {
                    self.assign(c, s, settings, limit)?;
                }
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

    fn buttons(&self, c: &Controls, generation: u64, pressed: DeviceResult<Option<Input>>) -> DeviceResult<()> {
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
        let mask = match pressed? {
            Some(Input::Buttons(mask)) => mask,
            Some(Input::Status) => return s.require_mouse(&limit),
            None => return Ok(()),
        };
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
            s.require_mouse(limit)?;
            s.state.keys.sniper = down;
            s.send(&[7, 0x13, 2, 0, if down { 0 } else { stage(self.link.model, &settings)? }], limit)?;
            return self.paint(s, &settings, limit);
        }
        let id = match action {
            Action::Brightness(_) => brightness(&settings),
            Action::Lock => "lock",
            Action::Profile | Action::ProfileDown => "profile",
            _ => stage_id(self.link.model, &settings),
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
                    Action::ProfileDown if *n == *min => *max,
                    Action::ProfileDown => *n - 1,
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
        self.controls.get().map_or(&[], |c| c.bindings.info.as_slice())
    }
    fn needs_hands(&self) -> bool {
        self.controls.get().is_some_and(|c| c.bindings.needs_hands())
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
        let c = self.controls.get().ok_or_else(gone)?;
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
            // A meter may have noticed a lost radio link between calls. Deliver the
            // matching release before attempting another takeover of an offline mouse.
            if !s.state.active
                && let Some(event) = s.state.keys.pending.pop_front()
            {
                return Ok(Some(c.deliver(event)));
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
