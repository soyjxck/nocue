// SPDX-License-Identifier: GPL-3.0-or-later
//! A processor that gets warm, and water that carries it away. Roughly like the PC that the fan curves were made for.
use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use nocue_cooler::fake;
use nocue_core::sensor::{SensorInfo, SensorKind, SensorSource, Values, ids};

use crate::{devices::Usb, pc};

pub struct Pc {
    pub rig: fake::Rig,
    pub usb: Usb,
    now: Mutex<Now>,
}

struct Now {
    load: f64,
    water: f64,
    pump_turns: bool,
    since: Instant,
}

const ROOM: f64 = 24.0;

impl Pc {
    pub fn new(folder: PathBuf) -> Self {
        let rig = fake::Rig::new();
        rig.controller.temp(300);
        // Nobody has tried this model, so its owner is asked.
        let second = fake::Controller::new(0x0c1c, "SECOND");
        second.temp(287);
        if let Ok(mut all) = rig.hid.controllers.lock() {
            all.push(second);
        }
        let now = Now { load: 12.0, water: 30.0, pump_turns: true, since: Instant::now() };
        Self { rig, usb: Usb::new(folder), now: Mutex::new(now) }
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn start(&'static self) {
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(500));
                self.step(0.5);
            }
        });
    }

    fn step(&self, seconds: f64) {
        let duties = self.rig.controller.payload("duty.read");
        let duty = |channel: usize| f64::from(duties.get(8 + 4 * channel).copied().unwrap_or(100)) / 100.0;
        let fans = (1..=6).map(duty).sum::<f64>() / 6.0;
        let mut now = self.now();
        let heat = 15.0 + 235.0 * now.load / 100.0;
        // Watts per degree. Without a pump nothing gets to the radiator.
        let flow = if now.pump_turns { 4.0 + 12.0 * fans } else { 0.5 };
        now.water += (heat - (now.water - ROOM) * flow) / 4200.0 * seconds * 3.0;
        let (water, pump_turns) = (now.water, now.pump_turns);
        drop(now);
        self.rig.controller.temp((water * 10.0) as i16);
        self.rig.controller.edit("speeds.read", |reply| {
            let speed = |channel: usize| match channel {
                0 if !pump_turns => 0.0,
                0 => 1400.0 + 1300.0 * duty(0),
                n => 200.0 + 1950.0 * duty(n) + 7.0 * n as f64,
            };
            for channel in 0..=6 {
                if let Some(bytes) = reply.get_mut(6 + 2 * channel..8 + 2 * channel) {
                    bytes.copy_from_slice(&(speed(channel) as u16).to_le_bytes());
                }
            }
        });
    }

    /// Whether there is such a thing.
    pub fn happen(&self, line: &str) -> bool {
        let (what, how) = line.split_once(' ').unwrap_or((line, ""));
        match (what, how) {
            ("load", percent) => percent.parse().map(|load: f64| self.now().load = load.clamp(0.0, 100.0)).is_ok(),
            ("pump", "on" | "off") => {
                self.now().pump_turns = how == "on";
                true
            }
            ("cooler", "in" | "out") => {
                let Ok(mut all) = self.rig.hid.controllers.lock() else { return false };
                all.retain(|cooler| cooler.info.path != self.rig.controller.info.path);
                if how == "in" {
                    all.insert(0, self.rig.controller.clone());
                } else {
                    for handle in self.rig.hid.opened().iter().filter(|handle| handle.belongs_to(&self.rig.controller)) {
                        handle.unplugged.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }
                true
            }
            _ => self.usb.happen(what, how),
        }
    }
}

pub struct Sensors;

impl SensorSource for Sensors {
    fn sensors(&self) -> Vec<SensorInfo> {
        [
            (ids::CPU_TEMPERATURE, "CPU package", SensorKind::Temperature),
            (ids::CPU_LOAD, "CPU load", SensorKind::Load),
            (ids::CPU_POWER, "CPU power", SensorKind::Power),
            (ids::GPU_TEMPERATURE, "GPU temperature", SensorKind::Temperature),
            (ids::GPU_LOAD, "GPU load", SensorKind::Load),
            (ids::MEMORY_LOAD, "Memory load", SensorKind::Load),
        ]
        .map(|(id, name, kind)| SensorInfo::new(id, name, kind))
        .into()
    }

    fn read_into(&mut self, values: &mut Values) {
        let now = pc().now();
        let time = now.since.elapsed().as_secs_f64();
        let wave = |period: f64| (time * std::f64::consts::TAU / period).sin();
        let load = (now.load + 4.0 * wave(7.0) + 3.0 * wave(23.0)).clamp(0.0, 100.0);
        let power = 15.0 + 235.0 * load / 100.0;
        values.extend(
            [
                (ids::CPU_LOAD, load),
                (ids::CPU_POWER, power),
                (ids::CPU_TEMPERATURE, now.water + 6.0 + power * 0.19),
                (ids::GPU_TEMPERATURE, 41.0 + 2.0 * wave(60.0)),
                (ids::GPU_LOAD, 5.0 + 3.0 * wave(11.0)),
                (ids::MEMORY_LOAD, 43.0),
            ]
            .map(|(id, value)| (id.to_owned(), value.round())),
        );
    }
}
