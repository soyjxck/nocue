// SPDX-License-Identifier: GPL-3.0-or-later
//! The page with everything that is measured, device by device, and how it went in the last minutes.

use nocue_core::{
    sensor::{SensorInfo, SensorKind, ids},
    state::SystemState,
};
use nocue_window::{Density, MainWindow, SensorGroup, SensorRow, SensorsData};

use crate::{
    logic::{devices, hardware, session::Session, units},
    pages::{
        home::{CHIP_SCALE, COOLANT_SCALE},
        trace::{Line, draw_line},
    },
    rows::Rows,
};

/// What a PC measures itself, the most important first.
const OF_PC: [&str; 6] = [ids::CPU_TEMPERATURE, ids::CPU_LOAD, ids::GPU_TEMPERATURE, ids::GPU_LOAD, ids::GPU_POWER, ids::MEMORY_LOAD];

#[derive(Default)]
pub struct ReadingsPage {
    /// The left column, and the right one of a wide window.
    columns: [Rows<SensorGroup>; 2],
    rows: Vec<Rows<SensorRow>>,
}

impl ReadingsPage {
    pub fn show(&mut self, session: &Session, window: &MainWindow) {
        let nothing = SystemState::default();
        let groups = groups(session, session.hardware().unwrap_or(&nothing));
        let is_wide = window.global::<Density>().get_wide();
        self.rows.resize_with(groups.len(), Rows::default);
        let mut columns: [Vec<SensorGroup>; 2] = Default::default();
        let mut high = [0, 0];
        for ((name, rows), model) in groups.into_iter().zip(&self.rows) {
            let column = usize::from(is_wide && high[1] < high[0]);
            high[column] += rows.len() + 2;
            columns[column].push(SensorGroup { name, rows: model.show(rows) });
        }
        let data = window.global::<SensorsData>();
        // Windows always has some readings of the PC itself. On Linux there can be none at all, and waiting doesn't change that.
        let is_waiting = cfg!(windows) || session.state().is_none();
        let nothing = if !columns[0].is_empty() {
            ""
        } else if is_waiting {
            "Waiting for readings from the noCUE service."
        } else {
            "No sensors found. On Linux, noCUE only reads those of supported Corsair devices."
        };
        data.set_waiting(is_waiting);
        data.set_nothing(nothing.into());
        let [left, right] = columns;
        data.set_left(self.columns[0].show(left));
        data.set_right(self.columns[1].show(right));
    }
}

/// Everything by what it belongs to: the PC itself first, and then its devices.
fn groups(session: &Session, hardware: &SystemState) -> Vec<(String, Vec<SensorRow>)> {
    let names = session.names();
    let is_plain = |s: &&SensorInfo| !s.id.contains('/');
    let of_cooler = |s: &&SensorInfo| s.id.starts_with(hardware::PLAIN);
    let mut pc: Vec<&SensorInfo> = hardware.sensors.iter().filter(|s| is_plain(s) && !of_cooler(s)).collect();
    pc.sort_by_key(|s| OF_PC.iter().position(|id| *id == s.id).unwrap_or(OF_PC.len()));
    let pc = pc.into_iter().map(|s| {
        let name = names.sensor(&s.id);
        row(session, s, if s.kind == SensorKind::Temperature { format!("{name} temperature") } else { name })
    });
    let mut groups = vec![("This PC".to_string(), pc.collect::<Vec<_>>())];
    // The plain ones are those of the first cooler, for when it says nothing by its own name.
    let first = hardware.channels.first().map(|c| c.device_id.as_str());
    for (device, _) in devices::sorted(hardware) {
        let own: Vec<(&str, &SensorInfo)> = hardware::sensors_of(hardware, &device.id).collect();
        let plain = hardware.sensors.iter().filter(|s| is_plain(s) && of_cooler(s) && first == Some(&device.id));
        let plain = plain.filter(|s| own.iter().all(|(part, _)| s.id.strip_prefix(hardware::PLAIN) != Some(part)));
        let all = own.iter().map(|(_, s)| *s).chain(plain);
        groups.push((names.device(&device.id), all.map(|s| row(session, s, names.measurement(&device.id, s))).collect()));
    }
    groups.retain(|(_, rows)| !rows.is_empty());
    groups
}

fn row(session: &Session, sensor: &SensorInfo, name: String) -> SensorRow {
    let read = |value: f64| units::reading(&sensor.id, value, sensor.kind, session.fahrenheit());
    let value = session.state().and_then(|s| s.values.get(&sensor.id)).map_or("–".into(), |value| read(*value));
    let line = session.history.line(&sensor.id);
    let known = || line.iter().flatten().copied().map(f64::from);
    let (lowest, highest) = (known().fold(f64::INFINITY, f64::min), known().fold(f64::NEG_INFINITY, f64::max));
    // Yes or no has no lowest and no highest.
    let has_line = sensor.kind != SensorKind::Switch && lowest <= highest;
    let (lowest_text, highest_text) = if has_line { (read(lowest), read(highest)) } else { Default::default() };
    let scale = match sensor.kind {
        SensorKind::Temperature if hardware::is_coolant(&sensor.id) => COOLANT_SCALE,
        SensorKind::Temperature => CHIP_SCALE,
        SensorKind::Load => (0.0, (highest as f32).max(100.0)),
        SensorKind::Battery => (0.0, 100.0),
        SensorKind::Voltage => (lowest as f32 * 0.95, highest as f32 * 1.05),
        _ => (0.0, highest as f32 * 1.2),
    };
    let drawn = if has_line { draw_line(&line, scale) } else { Line::default() };
    let spoken =
        if has_line { format!("{name}: {value}. Lowest {lowest_text}, highest {highest_text}") } else { format!("{name}: {value}") };
    SensorRow { name, value, lowest: lowest_text, highest: highest_text, line: drawn.line, dot: drawn.dot.unwrap_or(-1.0), spoken }
}
